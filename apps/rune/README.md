# OpenCodex Rune (macOS, development)

From the repository root with Rust 1.99, Node 24 and Bun:

```sh
bun install
bun canvas
cargo run --locked --manifest-path apps/rune/Cargo.toml
```

The default starts a private loopback Node gateway. `OPENCODE_URL` and
`OPENCODE_PASSWORD` select its upstream service as in web development. If a gateway
is already running, reuse it to avoid duplicate canvas triggers:

```sh
OPENCODEX_GATEWAY=http://127.0.0.1:4310 cargo run --locked --manifest-path apps/rune/Cargo.toml
```

Append `-- --snap /tmp/rune.png --scale 1` for an offscreen frame. Snapshot mode
waits for initial reads; interactive launch does them on a worker. The binary expects
the source tree and installed dependencies. See [PLAN.md](PLAN.md) for parity work.

Click a thread or use **+** beside a project. A new conversation is created on
first send. Return sends, Shift+Return inserts a line. Click the model or thinking
level to change the next prompt. `OPENCODEX_SESSION=ses_…` opens a specific
thread at startup, also useful with `--snap`.
