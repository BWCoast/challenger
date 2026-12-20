//! `rustc` build of the verified kernel: the very file that Rattle proves, `../src/kernel.rs`.
//!
//! `no_std`, no allocation, no `unsafe`, no dependency: it builds for WASM, iOS, Android, ARM64
//! and bare metal. The contracts and proofs are in `../src/lib.rt` and `../proofs/`.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

// The tests name the crate as Rattle does.
#[cfg(test)]
extern crate self as xrpl_light;

#[path = "../src/kernel.rs"]
pub mod kernel;

pub use kernel::*;

#[cfg(test)]
#[path = "../checks/src/tests.rs"]
mod tests;
