//! Does what the hub asks of the Wi-Fi radio.

use alloc::vec::Vec;

use embassy_futures::select::{Either, Either3, select, select3};
use embassy_net::Stack;
use embassy_time::{Duration, Timer, with_timeout};
use esp_hal::peripherals::WIFI;
use esp_println::println;
use esp_radio::wifi::{
    AuthenticationMethod, AuthenticationMethodConfig, Config, ConnectionError, DisconnectReason,
    WifiController, ap::AccessPointConfig, scan::ScanConfig, sta::StationConfig,
};
use t962_link::{Found, Net, NetState};
use t962_portal::NetCommand;

use crate::{Board, net::SETUP_IP};

fn net(state: NetState, ssid: &str) -> Net {
    Net {
        state,
        ssid: ssid.try_into().unwrap_or_default(),
        ..Default::default()
    }
}

fn tell(board: &Board, n: Net) {
    println!("Wi-Fi: {:?} {}", n.state, n.ssid);
    board.hub.borrow_mut().net_changed(n)
}

fn bars(rssi: i32) -> u8 {
    match rssi {
        -55.. => 4,
        -67.. => 3,
        -76.. => 2,
        _ => 1,
    }
}

#[embassy_executor::task]
pub async fn run(board: &'static Board, mut device: WIFI<'static>, home: Stack<'static>) {
    loop {
        // The radio is off until someone turns it on.
        let mut next = loop {
            match board.radio.receive().await {
                NetCommand::Off => tell(board, net(NetState::Off, "")),
                NetCommand::Scan => {}
                c => break c,
            }
        };
        let mut radio = match WifiController::new(device.reborrow(), Default::default()) {
            Ok(r) => r,
            Err(e) => {
                println!("The radio didn't start: {e:?}");
                Timer::after_secs(5).await;
                let _ = board.radio.try_send(next);
                continue;
            }
        };
        while next != NetCommand::Off {
            next = match next {
                NetCommand::Join { ssid, password } => {
                    join(board, &mut radio, home, &ssid, &password).await
                }
                NetCommand::PhoneSetup { ssid, password } => {
                    setup(board, &mut radio, &ssid, &password);
                    wait(board, &mut radio).await
                }
                _ => {
                    let _ = radio.set_config(&Config::Station(StationConfig::default()));
                    tell(board, net(NetState::Unset, ""));
                    wait(board, &mut radio).await
                }
            }
        }
        drop(radio);
        tell(board, net(NetState::Off, ""));
    }
}

/// Looks for networks when asked, and returns the next other command.
async fn wait(board: &Board, radio: &mut WifiController<'_>) -> NetCommand {
    loop {
        match board.radio.receive().await {
            NetCommand::Scan => scan(board, radio).await,
            c => return c,
        }
    }
}

async fn scan(board: &Board, radio: &mut WifiController<'_>) {
    let list = radio.scan_async(&ScanConfig::default().with_max(24)).await;
    let found: Vec<Found> = list
        .unwrap_or_default()
        .iter()
        .map(|a| Found {
            ssid: a.ssid.as_str().try_into().unwrap_or_default(),
            bars: bars(a.signal_strength as i32),
            locked: a.auth_method != Some(AuthenticationMethod::None),
        })
        .collect();
    println!("Wi-Fi: {} networks nearby", found.len());
    board.hub.borrow_mut().net_found(found)
}

fn setup(board: &Board, radio: &mut WifiController<'_>, ssid: &str, password: &str) {
    let ap = password.try_into().map(|key| {
        AccessPointConfig::default()
            .with_ssid(ssid.try_into().unwrap_or_default())
            .with_authentication(AuthenticationMethodConfig::Wpa2Personal(key))
            .with_max_connections(4)
    });
    let ok = ap.is_ok_and(|ap| {
        let both = Config::AccessPointStation(StationConfig::default(), ap);
        radio
            .set_config(&both)
            .inspect_err(|e| println!("Phone setup failed: {e:?}"))
            .is_ok()
    });
    let state = if ok { NetState::PhoneSetup } else { NetState::Unset };
    tell(
        board,
        Net {
            setup_password: password.try_into().unwrap_or_default(),
            ip: SETUP_IP.octets(),
            ..net(state, ssid)
        },
    )
}

/// Stays on a network until told otherwise.
async fn join(
    board: &Board,
    radio: &mut WifiController<'_>,
    home: Stack<'static>,
    ssid: &str,
    password: &str,
) -> NetCommand {
    let mut station = StationConfig::default().with_ssid(ssid.try_into().unwrap_or_default());
    station = match password.try_into() {
        Ok(key) if !password.is_empty() => {
            station.with_authentication(AuthenticationMethodConfig::Wpa2Personal(key))
        }
        _ => station.with_authentication(AuthenticationMethodConfig::Open),
    };
    let mut fails = 0;
    loop {
        if fails == 0 {
            tell(board, net(NetState::Joining, ssid));
        }
        let ready = radio.set_config(&Config::Station(station.clone()));
        let connect = async {
            ready?;
            with_timeout(Duration::from_secs(20), radio.connect_async())
                .await
                .unwrap_or(Err(esp_radio::wifi::WifiError::Other.into()))
        };
        let mut look = false;
        let result = {
            let other = async {
                loop {
                    match board.radio.receive().await {
                        NetCommand::Scan => look = true,
                        c => return c,
                    }
                }
            };
            match select(connect, other).await {
                Either::First(r) => r,
                Either::Second(c) => return c,
            }
        };
        if look {
            scan(board, radio).await
        }
        let state = match result {
            Ok(_) => match stay(board, radio, home, ssid).await {
                Some(c) => return c,
                None => {
                    fails = 0;
                    Timer::after_secs(1).await;
                    continue;
                }
            },
            Err(ConnectionError::Failed(i)) => {
                println!("Wi-Fi: refused, {:?}", i.reason);
                match i.reason {
                    DisconnectReason::NoAccessPointFound => NetState::NotFound,
                    DisconnectReason::AuthenticationFailed
                    | DisconnectReason::AuthenticationExpired
                    | DisconnectReason::FourWayHandshakeTimeout
                    | DisconnectReason::HandshakeTimeout
                    | DisconnectReason::MicFailure => NetState::WrongPassword,
                    _ => NetState::NotFound,
                }
            }
            Err(e) => {
                println!("Wi-Fi: {e:?}");
                NetState::NotFound
            }
        };
        fails += 1;
        // Routers drop a join now and then, so say it failed only after a second try.
        if fails > 1 {
            tell(board, net(state, ssid));
        }
        let pause = Timer::after_secs(if fails > 1 { 20 } else { 1 });
        if let Either::Second(c) = select(pause, wait(board, radio)).await {
            return c;
        }
    }
}

/// Reports the connection until it drops or another command comes in.
async fn stay(
    board: &Board,
    radio: &mut WifiController<'_>,
    home: Stack<'static>,
    ssid: &str,
) -> Option<NetCommand> {
    let mut last = None;
    loop {
        if let Some(c) = home.config_v4() {
            let n = Net {
                ip: c.address.address().octets(),
                bars: bars(radio.rssi().unwrap_or(-90)),
                ..net(NetState::Online, ssid)
            };
            if last.as_ref() != Some(&n) {
                last = Some(n.clone());
                tell(board, n)
            }
        }
        let tick = Timer::after_millis(if last.is_some() { 5000 } else { 200 });
        match select3(radio.wait_for_disconnect_async(), board.radio.receive(), tick).await {
            Either3::First(_) => return None,
            Either3::Second(NetCommand::Scan) => scan(board, radio).await,
            Either3::Second(c) => return Some(c),
            Either3::Third(()) => {}
        }
    }
}
