# Developing Wadi

Use stable Rust with rustfmt and Clippy. Start with [the protocol
notes](docs/protocols.md) and [architecture](docs/architecture.md).
Pick a narrow acceptance criterion from [the roadmap](docs/roadmap.md).
Update [current status](docs/status.md) in the same commit as progress,
new findings, resolved problems or changes in priority.
Use a feature or fix branch, include regression coverage and keep commits
small enough to review independently. Explain protocol versions, user-visible
changes and any untested environments. Keep Cargo.lock in version control.

CI follows stable Rust. A new Clippy release can flag code that passed
locally, including examples under `scripts/`. Compare `rustc -Vv` and
`cargo clippy --version` with the workflow's **Report Rust tool versions**
step. To reproduce the current stable checks without changing your default
toolchain, run the following in a fresh shell.

```sh
rustup toolchain install stable --profile minimal --component rustfmt,clippy
export RUSTUP_TOOLCHAIN=stable
```

Run the same checks as CI from the repository root.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked
cargo build --release --locked
target/release/wadi --check-config examples/init.lua
target/release/wadi --check-config examples/arrows.lua
cargo build --release --examples --locked
python3 -m compileall -q scripts
```

The default build contains no Smithay code. CI covers it in
[separate jobs](docs/testing.md#compositor-in-ci). For compositor changes
also run the following.

```sh
cargo clippy --workspace --all-targets --locked --features direct-input,nested-fixture -- -D warnings
cargo test --workspace --locked --features direct-input,nested-fixture
```

Open `target/doc/wadi_engine/index.html` for the engine and
`target/doc/wadi/index.html` for scrolling. Start with `cargo test --doc`
to run their examples without a compositor.
Use `actionlint .github/workflows/ci.yml` to check workflow changes.
When upgrading a pinned action, verify its commit against the upstream
release tag and keep the version comment current.

CI also runs the release binaries in [headless River](docs/testing.md#river-in-ci).
Use the [private River procedure](docs/testing.md#private-integration-session)
for a local run without a container. Include the compositor version,
the exact failing scenario and a minimal reproduction in a bug report.
Redact private titles, configuration and command arguments from logs.
Report observed behavior separately from expected behavior. Include the
[measurement procedure](docs/performance.md) for performance claims.

For dependency changes, inspect `cargo tree --locked` and the licenses
in `cargo metadata --locked --format-version 1`. Run `cargo audit` with
a current advisory database when available. Review vendored Lua and pinned
protocol XML separately. Follow [AGENTS.md](AGENTS.md) when using an agent.
River upstream does not accept generated submissions, including issues.
