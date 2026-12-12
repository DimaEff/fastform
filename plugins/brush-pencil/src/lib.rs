#![no_std]
#![forbid(unsafe_code)]
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "geometry is f32 by contract; `d` accumulates in f64 and is narrowed only at vertex emission"
)]
#![allow(
    clippy::float_cmp,
    reason = "exact comparisons guard zero-length segments, the reserved field and fixed clamps"
)]
#![allow(
    clippy::many_single_char_names,
    reason = "ribbon geometry uses the conventional t, n, q, d, w names from `design/46 §3.3`"
)]
#![allow(
    clippy::suboptimal_flops,
    reason = "`mul_add`/FMA is banned for cross-target determinism (`design/46 §3.4`)"
)]

//! The T0 pencil brush (`design/46 §3`).
//!
//! The crate is split into a thin `contract` layer that implements the
//! `fastform-api` traits and a `domain` layer with the pure, allocation-free
//! geometry algorithm. Nothing here reads a clock, allocates inside `push`, or
//! depends on the host, the renderer or the document crate.

extern crate alloc;

mod contract;
mod domain;

pub use contract::Pencil;
