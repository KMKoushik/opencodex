use std::{env, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=icons.mjs");
    println!("cargo:rerun-if-changed=../web/src/features/chat/provider-logos");
    println!("cargo:rerun-if-changed=../../bun.lock");
    let status = Command::new("node")
        .arg("icons.mjs")
        .arg(env::var_os("OUT_DIR").unwrap())
        .status()
        .expect("Node is required to build the Rune client");
    assert!(
        status.success(),
        "Run bun install at the repository root before building"
    );
}
