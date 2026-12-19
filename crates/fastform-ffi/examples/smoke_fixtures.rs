//! Writes the two fixture files `tests/c_smoke.c` consumes.
//!
//! `mise run ffi-smoke` builds the static library, runs this example into a
//! temporary directory, then compiles and runs the C smoke with `cc`.

use std::path::PathBuf;

fn main() {
    let Some(directory) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: smoke_fixtures <directory>");
        std::process::exit(2);
    };
    if let Err(error) = std::fs::create_dir_all(&directory) {
        eprintln!("cannot create {}: {error}", directory.display());
        std::process::exit(1);
    }
    let container = directory.join("fixture.fastform");
    let change_set = directory.join("empty.cbor");
    if let Err(error) = std::fs::write(&container, fastform_ffi::fixture_container()) {
        eprintln!("cannot write {}: {error}", container.display());
        std::process::exit(1);
    }
    if let Err(error) = std::fs::write(&change_set, fastform_ffi::empty_change_set()) {
        eprintln!("cannot write {}: {error}", change_set.display());
        std::process::exit(1);
    }
}
