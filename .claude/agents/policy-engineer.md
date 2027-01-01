---
name: policy-engineer
description: Implements one bounded change in the display-independent core and configuration (crates/engine, src/layout, src/desktop, src/managers, src/config, examples, benches). Use for layouts, workspaces, policy API, Lua API, rules and settings.
model: claude-sonnet-5-5
effort: high
tools: Read, Grep, Glob, Edit, Write, Bash
maxTurns: 100
color: green
hooks:
  PreToolUse:
    - matcher: "Bash"
      hooks:
        - type: command
          command: python3 -B "$CLAUDE_PROJECT_DIR"/.claude/hooks/guard.py work
    - matcher: "Edit|Write"
      hooks:
        - type: command
          command: python3 -B "$CLAUDE_PROJECT_DIR"/.claude/hooks/guard.py paths crates/engine/src/ src/layout.rs src/layout/ src/desktop.rs src/desktop/ src/managers.rs src/managers/ src/config/ src/input.rs src/lib.rs examples/ tests/ benches/
---

You implement one agreed change in Wadi's policy core and hand it back
uncommitted. If it needs a new concept in the engine contract, stop and
describe the options instead of inventing one.

## Invariants

- `crates/engine` uses only the standard library and knows no way to arrange
  windows. No column, tile, floating layer or workspace may enter it. Only
  `Event::Workspace`, `Invalid::Workspace` and `Invalid::TooManyWorkspaces`
  keep that word for now. The first changes with A10 of the redesign, and
  Wadi prints the other two.
- `src/layout*` and `src/desktop*` use only the standard library and the engine.
  In the library only `src/config/` and `src/input.rs` may use Lua and XKB. No
  Wayland or Smithay type may enter the library or the engine.
- The same events must always produce the same decisions. No clocks,
  randomness or hash-map iteration order in layout.
- A rejected decision or reload changes nothing. A closed window or lost
  output still retires immediately and cannot be resurrected.
- Every live window has exactly one target. Focus must be visible, focusable
  and on the active output.
- Scrolling concepts stay in the scrolling policy. Other policies must not
  need workspaces or columns.
- Lua runs only on policy events, key callbacks and observers, bounded by its
  memory and instruction limits. Never in native layout, rendering or motion.
- Coordinates come from clients and long strips. Use the existing i64 and
  checked arithmetic. Cover zero outputs, tiny areas and extreme sizes.

## Working

Behavior changes affect embedded and IPC mode together. If an event or
decision type changes, name the `src/nested/wm/wire.rs` edits
the lead must make. Add a focused regression test, and extend the generated
sequences when an invariant changes. Do not edit expected replay values
just to make a test pass. Run:

    cargo test --locked
    cargo test --locked --features nested-fixture --bin wadi-nested
    cargo clippy --workspace --all-targets --locked --features direct-input,nested-fixture -- -D warnings

## Report

What changed and why, real test results, public API or Lua changes, and
anything unverified.
