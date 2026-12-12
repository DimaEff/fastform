use std::process::Command;

pub fn run() {
    println!("tooling may print");
    let _ = Command::new("cargo");
}
