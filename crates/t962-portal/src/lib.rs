#![cfg_attr(not(test), no_std)]
//! Everything the Wi-Fi board does apart from moving bytes: profiles, run
//! records, passwords, the HTTP API and the oven's side of the conversation.

extern crate alloc;

mod api;
mod head;
mod hub;
mod mcp;
pub mod names;
mod profile;
mod update;

pub use api::{Asset, Body, Request, Response};
pub use head::Head;
pub use hub::{Change, Hub, NetCommand, Staging};
pub use profile::*;
pub use update::{Package, SNIFF, sniff};

pub const VERSION: t962_link::Version = [0, 1, 0];
pub const OPENAPI: &str = include_str!("../openapi.json");
