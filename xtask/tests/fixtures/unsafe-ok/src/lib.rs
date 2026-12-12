#![forbid(unsafe_code)]

// A comment may mention unsafe code without containing any.
pub fn label() -> &'static str {
    "unsafe"
}
