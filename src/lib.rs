//! diskwipe library: everything the CLI and the GUI share.
#![cfg(windows)]

pub mod disk;
pub mod guard;
pub mod gui;
pub mod ops;
pub mod report;
pub mod sanitize;
pub mod smart;
pub mod volumes;
pub mod win;
pub mod wipe;
