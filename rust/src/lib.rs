//! Shared library used by the CLI and GUI binaries.
//!
//! The device/protocol implementation lives in `main.rs` because it started as
//! the CLI; exposing it through this module avoids duplicating the hardware
//! code in the GUI binary.

#[path = "main.rs"]
#[allow(dead_code)]
pub mod cli;
