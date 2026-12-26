# Working on Wadi

Wadi is becoming its own Wayland compositor, written in Rust on Smithay and
configured in Lua. Its engine is a factory for window managers. It provides
the mechanisms and Rust or Lua plugins define the behavior. Native scrolling
is the default and recovery policy. The default binary is still a client of
River. Keep it working as a performance and behavior reference, but never
limit Wadi to what River supports. See docs/decisions/0006-own-compositor.md
and docs/decisions/0007-wm-factory.md.

The owner will use Wadi on their main computer. Aim for very low latency,
long battery life, a small footprint and daily reliability, in code they can
debug and maintain for years. Teach through small experiments when the owner
wants to learn. Explain consequential choices and ask before changing the
project's identity, interaction model or long-term direction.

## Priorities and boundaries

1. Protect correctness and stability, then input latency, idle CPU and power,
   memory, readability, extensibility and smoothness, in that order.
2. Keep the engine layout-agnostic. No scrolling, tiling or floating concept
   belongs in it or in a host. Plugins receive no raw input, Wayland objects,
   renderer handles, launch or session control. Keep the engine usable
   without a display or Lua. Keep reported state, policy, calculated geometry
   and presentation distinct.
3. Keep plugin behavior separate from user settings. Each plugin declares the
   settings and actions it accepts. Reject unsupported or mistyped ones before
   swapping and keep the working configuration. Prefer compile-time checks
   in Rust and validate Lua at load.
4. Keep Lua first class. Use $XDG_CONFIG_HOME/wadi/init.lua, falling back to
   ~/.config/wadi/init.lua. Supply defaults. Keep every frame path and native
   policy free of Lua. A selected Lua WM may compute targets on relevant
   policy events only.
5. Visual effects are optional, off by default and configured one by one.
   When disabled they add no passes, buffers, shaders, damage or wakeups.
6. Keep two ways to run the WM engine in the compositor: embedded direct calls
   and an IPC worker that can crash and restart without losing apps. Both use
   the same plugins and give the same decisions. Test and compare both in
   every compositor milestone. See docs/decisions/0008-wm-execution-modes.md.
7. Give mutable state one owner. Use stable IDs, explicit transitions and
   typed actions. Prefer one blocking event loop, no periodic idle work,
   no redundant requests and timers only while needed.
8. Use stable idiomatic Rust, small interfaces, explicit errors and safe code.
   Document invariants for any unavoidable unsafe operation. Avoid speculative
   abstractions, shared mutability, hidden allocations and panic paths.
   Review dependencies for maintenance, advisories, license, transitive cost,
   overhead, stability and alternatives.
9. Check official protocol XML and version-matched upstream source before
   depending on a protocol or Smithay feature. Follow version, lifecycle and
   transaction rules. Stopping Wadi on River must never end the session.
10. Wadi must work without a shell. `wadi-shell` is a separate future project,
   out of scope until Wadi is ready for daily use.

## Delegation

- The lead owns architecture, integration, `Cargo.toml`, branches and
  commits. It works directly on small tasks and anything that spans the
  engine contract and a host.
- Claude Code roles live in `.claude/agents/` with pinned models. Use
  `scout` to trace code or logs, `protocol-researcher` before adopting a
  capability, `compositor-engineer` and `policy-engineer` for bounded
  changes, `verifier` to run checks, `reviewer` before committing risky
  changes and `documenter` after results are verified.
- Delegate when it saves substantial context or gives an independent view.
  Supply the question, paths, acceptance criteria and known evidence.
  Run read-only roles in parallel when useful, but only one role that edits
  or builds at a time. Subagents never delegate or commit.
- Verify critical claims before relying on them. A hook in `.claude/hooks/`
  limits commands and paths. It catches mistakes and is not a sandbox.

## Workflow

- Inspect status and existing work first. Preserve user edits. Work on
  descriptive branches. Review and make small buildable Conventional Commits.
  Delete a branch only when its commits are contained in an accepted one.
  Add no `Co-Authored-By` or other AI attribution to commits.
  No history rewriting, pushing, releases or destructive cleanup without
  explicit permission.
- For each milestone define acceptance, research constraints, implement with
  tests, verify practically, review, document and commit. Work one feature
  at a time and prefer what brings daily use closer. Keep docs/roadmap.md
  honest about gaps.
- The owner keeps task prompts in ~/Git/wadi-prompts. When a milestone is
  accepted or the plan changes, update its README.md and CONTEXT.md too.
- Read docs/status.md before planning work. Update it in the same commit
  whenever work advances, a problem appears or changes, or priorities shift.
  Record evidence, remaining uncertainty and the next check. Follow the
  maintenance instructions in that file.
- Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace` and `cargo build --release`. The default build has
  no Smithay code. For compositor work also run clippy and tests with
  `--features direct-input,nested-fixture`. While working, run only the affected
  live tests with `scripts/check.py --only`, and all of them once before merging.
  Never hide failures.
  Add regression tests for fixes, generated sequences for layout invariants
  and isolated private sessions for protocol changes. Never test input
  injection, session control or output changes against a personal desktop.
- Measure before claiming performance. Record workload, environment and
  limitations. Keep docs synchronized. Report milestones, reasoning, checks,
  commits, remaining risks and next steps. Never submit generated content to
  River upstream, including issues, per its contribution policy.
