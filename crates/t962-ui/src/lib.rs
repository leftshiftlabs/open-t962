#![cfg_attr(not(test), no_std)]
//! The oven's front panel. Takes key presses, elapsed time and temperatures,
//! and draws 128x64 frames. It never touches the heater.

pub mod app;
mod edit;
pub mod gfx;
pub mod profile;
mod scenes;
mod shape;
pub mod typing;
mod wifi;

pub use app::{App, Key, Screen, VERSION};
pub use gfx::Fb;
pub use scenes::{climbing, tops};
pub use t962_link::Fault;
