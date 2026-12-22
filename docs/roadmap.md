# Roadmap and acceptance criteria

Wadi is ready for experiments in an isolated River session. Development has
reached an end-to-end scrolling desktop. Daily use on a physical machine
remains a separate verification milestone.

## What runs today

The first functional manager used the standalone layout engine. This let us
test the same geometry in a unit test and in a real River transaction.
Reload shipped alongside the Lua loader so a malformed edit could be tested
without restarting the desktop.

| Stage | Acceptance criterion | Evidence |
|---|---|---|
| 0. Feasibility | Identify the protocol contract, differences from river-classic and compositor limits | [XML and source review](protocols.md), registry probe on River 0.5.2 |
| 1. Tooling | Check a locked stable Rust build, tests, documentation and example configuration | [Local checks](../CONTRIBUTING.md) and [GitHub Actions](https://github.com/hamza-rx12/wadi-wm/actions/runs/50702951112) passed including the headless River suite |
| 2–4. First manager | Discover versions, manage objects, interact by keyboard and release the role without ending applications | Private session with real terminals, duplicate manager rejection and handoff |
| 5–6. Scrolling | Preserve membership and focus under generated operations, reveal off-screen columns and clip real buffers | [Layout tests](../tests/layout.rs) and pixel checks with accepting, oversized and undersized clients |
| 7. Lua | Start with defaults, validate settings, bind actions and reject a broken reload | [CLI tests](../tests/cli.rs) and live reload including a blocked module path |
| 8. Interaction | Stack, split, float, resize, restore fullscreen and cancel interrupted drags | Virtual keyboard, pointer, xdg-shell and [GTK dialog tests](testing.md#gtk-and-xwayland) |
| 9. Workspaces | Keep independent views and sizes across transfers and unplug events | [Desktop tests](../tests/desktop.rs), rotated and scaled virtual displays, zero-output startup of a client |
| 10. Motion | Interrupt a translation, settle exactly and stop requesting work | Opt-in motion passed headless reversal and idle checks. Display pacing remains open. |
| 11. Scripting | Compile rules, load modules, isolate observer errors and replace bindings atomically | [Lua scenarios](testing.md) including stale IDs and a protocol trace of a callback-only reload |
| 12. Readiness | Validate recovery, resource use and latency under sustained use | [First measurements](performance.md) and [stress results](testing.md) available. Hardware and longer trials remain open. |

## Separating policy from the host

R01 records the [scrolling contract](testing.md#scrolling-contract) on River.
R02 adds a [display-free replay](testing.md#scrolling-replay) and a
[native cost baseline](performance.md#r02-native-baseline) for navigation
and arrangement. The replay checks target and clip geometry. River node
order and physical display timing remain outside that test.
[Interchangeable policies and a later Smithay host](decisions/0004-scrolling-contract.md)
remain planned.

R03 adds [atomic decision validation](architecture.md#live-facts-and-decisions).
Pure tests cover rejected batches and 5,000 lifecycle steps including
retirement with zero outputs.

R04 moves [scrolling commands and drag geometry](architecture.md#scrolling-commands)
into the display-independent desktop. Ordered edits and stale drags have
direct regression coverage.

R05 drives the replay through the [Rust engine](architecture.md#dispatching-a-policy-batch).
It checks the accepted stack as well as focus and geometry.

R06 feeds River lifecycle and actions into one engine. The private suite
checks exact focus request counts, lock interruption, output loss and
client survival.

R07 [presents accepted targets and stacking](architecture.md#presenting-decisions).
Tests cover overlapping placements, explicit hiding, clipped clients and
policy-free redraws. [Measured engine overhead](performance.md#r07-engine-comparison)
remains relevant for large layouts. Physical latency and power remain open.

R08 adds [local policy definitions](architecture.md#local-policy-definitions).
The loader uses scrolling metadata and keeps existing Lua names.

R09 registers [floating_rust](floating.md) in a local development example.
The public API replay checks geometry, stacking, snapping and output loss.

R10 adds [native recovery](configuration.md#native-recovery). Fault
injection covers invalid batches and late lifecycle changes. Headless
River checks client survival, the reserved chord and lock suppression.

R11 adds [atomic replacement](architecture.md#atomic-replacement).
The private River suite exercises native reloads. Cross-policy activation
was first exercised in the local host.

R12 selects built-in Rust policies from Lua. R13 adds a bounded Lua policy
adapter over the semantic engine events and validated decisions. Focused tests
compare event ordering with a Rust policy, preserve full-width IDs, reject
invalid proposals, and run throwing, looping and memory-exhausting callbacks
in timeout-controlled child processes. The private River suite checks live
switches, Rust settings reload, rejection of a failing Lua candidate and
native recovery with three clients.

R14 adds an independent [Lua floating policy](floating.md) alongside
the Rust example. Both pass the shared decision replay and configuration
matrix. [Private River checks](testing.md#floating-parity-and-reload)
cover settings, local module replacement and rollback with three clients.
Changing policy code resets private history.

R15 generates [LuaLS settings](configuration.md#neovim-completion-with-luals)
offline from the validated policy descriptors. The [LuaLS 3.19.1 check](testing.md#luals-settings)
confirms completion and unknown-field diagnostics on both floating factories.
Refresh definitions explicitly after schema edits.

R16 checks [both floating profiles](testing.md#live-floating-clients) on
private River with screenshot samples and per-client input records.
Two survivors remained reachable across unplug, recovery and handoff.
Fault ordering during recovery is covered in replay. Runtime costs and
physical daily-use trials remain open.

## Known issues and next trials

1. **Recover from real client failures.** Keep testing simultaneous exits with
   both the xdg-shell fixture and ordinary applications. River can report
   configure timeouts during mass termination. Foot 1.28.0 has an intermittent
   protocol failure during concurrent termination, also seen in a separate
   Sway session. Keep the strict check and retest newer versions. Exercise
   browser dialogs, popups and size-constrained applications on hardware.
   On virtual outputs the [xdg-shell fixture](testing.md) verifies changing
   dialog limits and [Chromium](testing.md#chromium) exercises secondary
   windows and native pickers. Follow up on the X11 property and window
   errors at GTK shutdown.
2. **Verify on hardware.** In a disposable session, try a physical keyboard,
   mouse, hotplug, mixed DPI and rotation. Test a real locker, suspend, resume,
   repeated monitor power cycles and recovery after replacing Wadi. The
   headless tests exercise abrupt replacement under a lock. Review the
   [limits on recovering locks and dialog parents](protocols.md#replacing-the-manager).
   Confirm that no windows become inaccessible. Reconnected monitors get new logical
   identities. Workspace placement is in memory for the current process.
3. **Establish a longer baseline.** Compare idle and active samples over a
   full working day, including memory, descriptors, CPU, battery use and
   input latency. Measure displayed frame intervals on several refresh rates
   before considering enabling animation by default.
4. **Decide which extensions earn their cost.** All seats currently share
   focus. Evaluate independent seat policy and the opt-in
   [key repeat settings](configuration.md#repeating-held-keys) with real
   input hardware. The tested River extensions
   provide no global touchpad swipe binding or general WM animation clock.
   Revisit gestures when protocol support changes. Add IPC only for a
   concrete runtime control need.

Before distributing Wadi, select a project license and review dependency
and protocol notices.
