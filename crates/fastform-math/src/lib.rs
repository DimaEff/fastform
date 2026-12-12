#![no_std]
#![forbid(unsafe_code)]

//! Deterministic, allocation-free math for `FastForm`.
//!
//! The crate is empty in M0. It depends on `libm` so that trigonometry and
//! other floating-point functions stay available without `std`; the geometry
//! itself arrives in M2.
