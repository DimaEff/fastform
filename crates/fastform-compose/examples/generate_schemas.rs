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
    fastform_compose::generate_all(&root)?;
    let tokens = root.join(fastform_compose::ui::TOKENS_PATH);
    if tokens.is_file() {
        let text = std::fs::read_to_string(&tokens)?;
        let rendered = fastform_compose::ui::render_ui_tokens(&text)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        let output = root.join(fastform_compose::ui::UI_TOKENS_PATH);
        if let Some(parent) = output.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(output, rendered)?;
    }
    Ok(())
}
