# Working on Wadi

Today Wadi is an independent Rust window manager for modern River. River
composites and remains the reference while we extract a display-independent
engine with interchangeable Rust and Lua policies. Keep native scrolling as
the default and recovery policy. A lightweight Smithay compositor is planned
later. Wadi must work without a shell. See docs/decisions/0004-scrolling-contract.md.

Aim for a minimal, reliable daily driver with low latency, power use and
memory footprint that its owner can debug and maintain for years. Teach
through small experiments when the owner wants to learn. Explain consequential
choices and ask before changing the project's identity, interaction model or
long-term direction.

## Priorities and boundaries

1. Protect correctness and stability, then input latency, idle CPU and power,
   memory, readability, extensibility and smoothness, in that order.
2. Read docs/protocols.md and check official XML and upstream source before
   depending on a compositor feature. Follow version, lifecycle and transaction
   rules. Never exit the compositor as a side effect of stopping Wadi.
3. Keep layout deterministic and usable without River, Wayland or Lua. Keep
   reported state, policy, calculated geometry and presentation distinct.
   Give mutable state one owner. Use stable IDs, explicit transitions and
   typed actions. Prefer one blocking event loop, no periodic idle work,
   no redundant requests and timers only while needed.
4. Use stable idiomatic Rust, small interfaces, explicit errors and safe code.
   Document invariants for any unavoidable unsafe operation. Avoid speculative
   abstractions, shared mutability, hidden allocations and panic paths.
   Review dependencies for maintenance, advisories, license, transitive cost,
   overhead, stability and alternatives.
5. Keep Lua first class. Use $XDG_CONFIG_HOME/wadi/init.lua, falling back to
   ~/.config/wadi/init.lua. Supply defaults. Validate before swapping config.
   Keep native layout and all frame paths free of Lua. Once Lua policies
   are supported, allow Lua to compute targets only for an explicitly
   selected Lua WM on relevant policy events. Isolate optional failures
   and diagnose errors with context.

## Delegation

- The Astra lead handles architecture, implementation, debugging, test
  design and execution, integration, code review and commits directly.
- Delegate only when it saves substantial context. Use the Luna explorer
  for targeted read-only tracing or large log analysis and the Luna
  documenter for documentation based on verified results. Use only these
  two project roles, one at a time. Subagents never delegate.
- Give helpers a focused question and relevant paths. Assign documentation
  files exclusively. Verify critical claims. Work directly for small tasks
  or if the requested Luna role is unavailable.
- Request concise evidence and failure excerpts. Avoid duplicate scans and
  test runs. The lead runs the full workflow once before handoff.

## Workflow

- Inspect status and existing work first. Preserve user edits. Work on
  descriptive branches. Review and make small buildable Conventional Commits.
  No history rewriting, pushing, releases or destructive cleanup without
  explicit permission.
- For each milestone define acceptance, research constraints, implement with
  tests, verify practically, review, document and commit. Prioritize a small
  usable end-to-end manager. Keep docs/roadmap.md honest about gaps.
- Read docs/status.md before planning work. Update it in the same commit
  whenever work advances, a problem appears or changes, or priorities shift.
  Record evidence, remaining uncertainty and the next check. Follow the
  maintenance instructions in that file.
- Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace` and `cargo build --release`. Never hide failures.
  Add regression tests for fixes, generated sequences for layout invariants
  and isolated headless River tests for protocol changes. Never test input
  injection, session control or output changes against a personal desktop.
- Measure before claiming performance. Record workload, environment and
  limitations. Keep docs synchronized. Report milestones, reasoning, checks,
  commits, remaining risks and next steps. Never submit generated content to
  River upstream, including issues, per its contribution policy.
