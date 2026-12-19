# Developing Wadi

Use stable Rust with rustfmt and Clippy. Start with [the protocol
notes](docs/protocols.md) and [architecture](docs/architecture.md).
Pick a narrow acceptance criterion from [the roadmap](docs/roadmap.md).
Use a feature or fix branch, include regression coverage and keep commits
small enough to review independently. Explain protocol versions, user-visible
changes and any untested environments. Keep Cargo.lock in version control.

Run the same checks as CI from the repository root.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --release --locked
```

Use an isolated session for protocol tests. Report observed behavior separately
from expected behavior. Include reproducible measurements for performance claims.
