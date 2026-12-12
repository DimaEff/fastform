#![no_std]
#![forbid(unsafe_code)]

//! Deterministic, allocation-free math for `FastForm`.
//!
//! The crate is empty in M0; the geometry itself arrives in M2. `libm` is
//! added together with the first transcendental function, so the dependency
//! graph carries no crate that nothing uses yet.
