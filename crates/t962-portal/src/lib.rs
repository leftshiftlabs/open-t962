#![cfg_attr(not(test), no_std)]
//! Everything the Wi-Fi board does apart from moving bytes: profiles, run
//! records, passwords, the HTTP API and the oven's side of the conversation.

extern crate alloc;

mod api;
mod export;
mod head;
mod hub;
mod mcp;
pub mod names;
mod profile;
mod repair;
pub mod release;
pub mod slots;
mod update;
mod updates;
mod zone;

pub use api::{Asset, Body, List, Request, Response};
pub use export::{Export, Post, Reply};
pub use head::Head;
pub use hub::{Change, DIPPED, Hub, NetCommand, Staging};
pub use profile::*;
pub use repair::{BOOT, ROM_BAUD, Wires, repair};
pub use updates::{Fetch, Updates};
pub use update::{Package, SNIFF, sniff};

pub const VERSION: t962_link::Version = t962_link::version(env!("CARGO_PKG_VERSION"));
pub const OPENAPI: &str = include_str!("../openapi.json");
