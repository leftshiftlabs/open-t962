//! Commands over USB, for setting up Wi-Fi without the oven's panel.

use alloc::string::String;

use esp_hal::{Async, usb::usb_serial_jtag::UsbSerialJtag};
use esp_println::println;
use t962_link::NetState;

use crate::{Board, bridge, restart};

const HELP: &str = "\
status    what the board is doing
wifi      join a network: the next two lines are its name and password
networks  scan for networks
off       turn the radio off
password  show the web password
restart
oven      connect USB to the oven's serial line, for tools/oven.py";

#[embassy_executor::task]
pub async fn run(board: &'static Board, mut usb: UsbSerialJtag<'static, Async>) {
    loop {
        match line(&mut usb).await.as_str() {
            "" => {}
            "status" => status(board),
            "wifi" => {
                println!("Network name:");
                let ssid = line(&mut usb).await;
                println!("Password, empty for none:");
                let password = line(&mut usb).await;
                if ssid.is_empty() || ssid.len() > 32 || (1..8).contains(&password.len()) {
                    println!("A name has 1 to 32 letters and a password 8 to 63.");
                } else {
                    board.hub.borrow_mut().join(&ssid, &password)
                }
            }
            "networks" => board.hub.borrow_mut().scan(),
            "off" => board.hub.borrow_mut().wifi_off(),
            "password" => match &board.hub.borrow().password {
                Some(p) => println!("Web password: {p}"),
                None => println!("Password mode is off"),
            },
            "restart" => restart(board).await,
            "oven" if board.hub.borrow().heating() => println!("The oven is running. Stop it first."),
            "oven" => bridge::listen(board, &mut usb).await,
            _ => println!("{HELP}"),
        }
    }
}

async fn line(usb: &mut UsbSerialJtag<'static, Async>) -> String {
    let mut text = String::new();
    loop {
        let mut b = [0];
        if !matches!(usb.read_async(&mut b).await, Ok(1)) {
            continue;
        }
        match b[0] {
            b'\r' | b'\n' => return text,
            8 | 127 => drop(text.pop()),
            // Only ASCII gets through, which covers Wi-Fi passwords.
            b @ 32..=126 if text.len() < 64 => text.push(b as char),
            _ => {}
        }
    }
}

fn status(board: &Board) {
    let hub = board.hub.borrow();
    let n = &hub.net;
    let [a, b, c, d] = n.ip;
    println!("open-t962 {}", env!("CARGO_PKG_VERSION"));
    println!("Wi-Fi: {:?} {}", n.state, n.ssid);
    if n.state == NetState::Online {
        println!("Address: http://{a}.{b}.{c}.{d} or http://t962.local");
    }
    match hub.oven_version {
        Some([a, b, c]) if hub.oven_alive() => println!("Oven: {a}.{b}.{c}"),
        _ => println!("Oven: not answering"),
    }
    println!("Memory: {} bytes free", esp_alloc::HEAP.free());
    println!("Up for {} s", crate::now() / 1000);
}
