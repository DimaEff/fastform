use std::collections::HashMap;
use std::process::Command;

pub fn report() {
    println!("geometry crates do not print");
}

pub fn cache() -> HashMap<u32, u32> {
    HashMap::new()
}

pub fn spawn() -> Command {
    Command::new("cargo")
}
