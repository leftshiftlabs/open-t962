//! Both networks: the home one and the phone setup one.

use alloc::boxed::Box;
use core::net::Ipv4Addr;

use embassy_executor::Spawner;
use embassy_net::{
    Config, DhcpConfig, IpEndpoint, Ipv4Cidr, Runner, Stack, StackResources, StaticConfigV4,
    dns::DnsQueryType,
    udp::{PacketMetadata, UdpSocket},
};
use embassy_time::{Duration, Timer, with_timeout};
use esp_hal::{peripherals::WIFI, rng::Rng};
use esp_println::println;
use esp_radio::wifi::Interface;
use t962_portal::names;

use crate::{Board, now, radio, update, web};

pub const NAME: &str = "t962";
pub const SETUP_IP: Ipv4Addr = Ipv4Addr::new(192, 168, 4, 1);
const MDNS: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);

pub fn start(spawner: Spawner, board: &'static Board, wifi: WIFI<'static>) {
    let seed = || (Rng::new().random() as u64) << 32 | Rng::new().random() as u64;
    let mut dhcp = DhcpConfig::default();
    dhcp.hostname = NAME.try_into().ok();
    let (home, home_runner) = embassy_net::new(
        Interface::station(),
        Config::dhcpv4(dhcp),
        Box::leak(Box::new(StackResources::<14>::new())),
        seed(),
    );
    let fixed = StaticConfigV4 {
        address: Ipv4Cidr::new(SETUP_IP, 24),
        gateway: None,
        dns_servers: Default::default(),
    };
    let (setup, setup_runner) = embassy_net::new(
        Interface::access_point(),
        Config::ipv4_static(fixed),
        Box::leak(Box::new(StackResources::<6>::new())),
        seed(),
    );
    spawner.spawn(stack(home_runner).expect("task"));
    spawner.spawn(stack(setup_runner).expect("task"));
    spawner.spawn(radio::run(board, wifi, home).expect("task"));
    for _ in 0..web::HOME {
        spawner.spawn(web::serve(board, home, false).expect("task"));
    }
    for _ in 0..web::SETUP {
        spawner.spawn(web::serve(board, setup, true).expect("task"));
    }
    spawner.spawn(addresses(setup).expect("task"));
    spawner.spawn(every_name(setup).expect("task"));
    spawner.spawn(our_name(home).expect("task"));
    spawner.spawn(clock(board, home).expect("task"));
    spawner.spawn(update::run(board, home).expect("task"));
}

#[embassy_executor::task(pool_size = 2)]
async fn stack(mut runner: Runner<'static, Interface>) -> ! {
    runner.run().await
}

/// Gives phones on the setup network an address.
#[embassy_executor::task]
async fn addresses(setup: Stack<'static>) {
    let ip = |n| Ipv4Addr::new(192, 168, 4, n);
    let mut server = leasehund::DhcpServer::<8, 1>::new(
        SETUP_IP,
        Ipv4Addr::new(255, 255, 255, 0),
        SETUP_IP,
        SETUP_IP,
        ip(10),
        ip(17),
    );
    let _ = server.run(setup).await;
}

struct Udp {
    meta: [[PacketMetadata; 4]; 2],
    data: [[u8; 1024]; 2],
}

impl Udp {
    fn new() -> Box<Self> {
        Box::new(Udp {
            meta: [[PacketMetadata::EMPTY; 4]; 2],
            data: [[0; 1024]; 2],
        })
    }

    fn socket<'a>(&'a mut self, stack: Stack<'a>, port: u16) -> UdpSocket<'a> {
        let [m1, m2] = &mut self.meta;
        let [d1, d2] = &mut self.data;
        let mut s = UdpSocket::new(stack, m1, d1, m2, d2);
        s.bind(port).expect("free port");
        s
    }
}

/// Makes phones on the setup network open our page by themselves.
#[embassy_executor::task]
async fn every_name(setup: Stack<'static>) {
    let mut udp = Udp::new();
    let socket = udp.socket(setup, 53);
    let mut buf = [0; 512];
    loop {
        if let Ok((n, from)) = socket.recv_from(&mut buf).await
            && let Some(reply) = names::everything(&buf[..n], SETUP_IP.octets())
        {
            let _ = socket.send_to(&reply, from.endpoint).await;
        }
    }
}

/// Answers to `t962.local`.
#[embassy_executor::task]
async fn our_name(home: Stack<'static>) {
    let mut udp = Udp::new();
    let mut socket = udp.socket(home, 5353);
    socket.set_hop_limit(Some(255));
    let _ = home.join_multicast_group(MDNS);
    let everyone = IpEndpoint::new(MDNS.into(), 5353);
    let mut buf = Box::new([0; 1024]);
    let mut told = None;
    loop {
        let got = with_timeout(Duration::from_secs(1), socket.recv_from(&mut buf[..])).await;
        let ip = home.config_v4().map(|c| c.address.address().octets());
        let reply = match (ip, got) {
            (Some(ip), _) if told != Some(ip) => Some(names::announce(NAME, ip)),
            (Some(ip), Ok(Ok((n, _)))) => names::local(&buf[..n], NAME, ip),
            _ => None,
        };
        told = ip;
        if let Some(r) = reply {
            let _ = socket.send_to(&r, everyone).await;
        }
    }
}

/// Sets the clock from the internet, so runs carry a date.
#[embassy_executor::task]
async fn clock(board: &'static Board, home: Stack<'static>) {
    loop {
        home.wait_config_up().await;
        let time = with_timeout(Duration::from_secs(10), ask_time(home)).await;
        let wait = match time.ok().flatten() {
            Some(unix) => {
                board.hub.borrow_mut().clock = Some(unix - now() as u64 / 1000);
                6 * 3600
            }
            None => 60,
        };
        Timer::after_secs(wait).await;
    }
}

async fn ask_time(home: Stack<'static>) -> Option<u64> {
    let found = home.dns_query("pool.ntp.org", DnsQueryType::A).await.ok()?;
    let mut udp = Udp::new();
    let socket = udp.socket(home, 0);
    let mut packet = [0; 48];
    packet[0] = 0x23;
    // Sent back to us, so an answer to someone else's question can't pass.
    let mark = Rng::new().random().to_be_bytes();
    packet[40..44].copy_from_slice(&mark);
    let server = IpEndpoint::new(*found.first()?, 123);
    socket.send_to(&packet, server).await.ok()?;
    let mut reply = [0; 128];
    let (n, _) = socket.recv_from(&mut reply).await.ok()?;
    if n < 48 || reply[24..28] != mark || reply[1] == 0 {
        return None;
    }
    let secs = u32::from_be_bytes([reply[40], reply[41], reply[42], reply[43]]);
    // The counter starts over in 2036.
    let unix = secs.wrapping_sub(2_208_988_800) as u64;
    println!("Clock set");
    (unix > 1_700_000_000).then_some(unix)
}
