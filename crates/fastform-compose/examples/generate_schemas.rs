//! Regenerates `contracts/schema/v1/` from the Rust contract types.
//!
//! Run from the repository root:
//!
//! ```text
//! cargo run -p fastform-compose --example generate_schemas
//! ```

use std::path::PathBuf;

fn main() -> std::io::Result<()> {
    let root = std::env::args_os()
        .nth(1)
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    fastform_compose::generate_all(&root)
}
