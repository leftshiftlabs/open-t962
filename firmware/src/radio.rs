//! Does what the hub asks of the Wi-Fi radio.

use alloc::vec::Vec;

use embassy_futures::select::{Either, Either3, select, select3};
use embassy_net::Stack;
use embassy_time::{Duration, Timer, with_timeout};
use esp_hal::peripherals::WIFI;
use esp_println::println;
use esp_radio::wifi::{
    PowerSaveMode,
    AuthenticationMethod, AuthenticationMethodConfig, Config, ConnectionError, DisconnectReason,
    WifiController, ap::AccessPointConfig, scan::ScanConfig, sta::StationConfig,
};
use t962_link::{Found, Net, NetState};
use t962_portal::{DIPPED, NetCommand};

use crate::{Board, net::SETUP_IP, now};

/// 15 dBm, in quarters. At full power many small ESP32-S3 boards can hear the
/// router well but garble what they send, and never get to join.
const POWER: i8 = 60;
/// 11 dBm, for when the router is near. The board may run off the oven's own
/// supply, which has little to spare, and sending takes the most.
const QUIET: i8 = 44;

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
    let mut failed = 0;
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
                failed += 1;
                if failed > 2 && now() > 60_000 {
                    crate::restart(board).await
                }
                Timer::after_secs(2).await;
                let _ = board.radio.try_send(next);
                continue;
            }
        };
        failed = 0;
        let _ = radio.set_power_saving(PowerSaveMode::Minimum);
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
    let list = list.unwrap_or_default();
    for a in &list {
        println!(
            "  {:32} channel {:2}  {} dBm  {:?}",
            a.ssid.as_str(), a.channel, a.signal_strength, a.auth_method
        );
    }
    let found: Vec<Found> = list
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
            .and_then(|()| radio.set_max_tx_power(POWER))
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
        let power = if fails % 2 == 0 { QUIET } else { POWER };
        if fails == 0 {
            tell(board, net(NetState::Joining, ssid));
        }
        let ready = radio
            .set_config(&Config::Station(station.clone()))
            .and_then(|()| radio.set_max_tx_power(power));
        let connect = async {
            ready?;
            with_timeout(Duration::from_secs(20), radio.connect_async())
                .await
                .unwrap_or(Err(esp_radio::wifi::WifiError::Other.into()))
        };
        let result = match select(connect, board.radio.receive()).await {
            Either::First(r) => r,
            // Someone is waiting for the list, so joining can wait.
            Either::Second(NetCommand::Scan) => {
                scan(board, radio).await;
                continue;
            }
            Either::Second(c) => return c,
        };
        let state = match result {
            Ok(_) => match stay(board, radio, home, ssid, power).await {
                Some(c) => return c,
                None => {
                    fails = 0;
                    Timer::after_secs(1).await;
                    continue;
                }
            },
            Err(ConnectionError::Failed(i)) => {
                println!("Wi-Fi: refused, {:?}", i.reason);
                // Routers give all sorts of reasons for turning down a wrong password.
                match i.reason {
                    DisconnectReason::NoAccessPointFound => NetState::NotFound,
                    _ => NetState::WrongPassword,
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
    mut power: i8,
) -> Option<NetCommand> {
    let mut last = None;
    let mut awake = None;
    loop {
        // Listening all the time takes more than everything else on the board, and
        // could be what the power couldn't take.
        let hurry = {
            let hub = board.hub.borrow();
            hub.reset != DIPPED && (board.updating.get() || hub.in_a_hurry())
        };
        if awake != Some(hurry) {
            awake = Some(hurry);
            let _ = radio.set_power_saving(if hurry { PowerSaveMode::None } else { PowerSaveMode::Minimum });
        }
        let enough = match radio.rssi().unwrap_or(-90) {
            -60.. => QUIET,
            ..-68 => POWER,
            _ => power,
        };
        if enough != power {
            power = enough;
            let _ = radio.set_max_tx_power(power);
        }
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
        let tick = Timer::after_millis(if last.is_some() { 1000 } else { 200 });
        match select3(radio.wait_for_disconnect_async(), board.radio.receive(), tick).await {
            Either3::First(_) => return None,
            Either3::Second(NetCommand::Scan) => scan(board, radio).await,
            Either3::Second(c) => return Some(c),
            Either3::Third(()) => {}
        }
    }
}
