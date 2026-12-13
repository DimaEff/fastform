#![forbid(unsafe_code)]

//! The persistent state machine of `FastForm`: generations, activation
//! trials, durable safe mode, the crash journal, quarantine and GC.
//!
//! This is the M3 skeleton: the package exists so the conformance harness can
//! take a dev-dependency on it and so a test added to the new crate is legal
//! greenfield red evidence (`design/47-store-generations.md`). Task 1 of
//! `plan/58-m3-store.md` fills it with the store's types.
