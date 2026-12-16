use std::{env, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=icons.mjs");
    println!("cargo:rerun-if-changed=../../packages/canvas/src/annotation-overlay.ts");
    println!("cargo:rerun-if-changed=../web/src/features/chat/provider-logos");
    println!("cargo:rerun-if-changed=../web/src/features/theme");
    println!("cargo:rerun-if-changed=../web/src/features/apps/app-glyphs.ts");
    println!("cargo:rerun-if-changed=../../packages/contracts/src/canvas-glyphs.ts");
    println!("cargo:rerun-if-changed=../web/src/features/shortcuts/commands.ts");
    println!("cargo:rerun-if-changed=../../bun.lock");
    let status = Command::new("node")
        .args(["--import", "tsx"])
        .arg("icons.mjs")
        .arg(env::var_os("OUT_DIR").unwrap())
        .status()
        .expect("Node is required to build the Rune client");
    assert!(
        status.success(),
        "Run bun install at the repository root before building"
    );
}
