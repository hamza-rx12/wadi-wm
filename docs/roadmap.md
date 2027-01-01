# Roadmap and acceptance criteria

See [current status](status.md) for active problems, recent evidence and the next check.

Wadi manages an end-to-end scrolling desktop on River and in its own nested
Smithay host. The goal is now [its own compositor](decisions/0006-own-compositor.md)
for daily use, with [window managers as plugins](decisions/0007-wm-factory.md).

## Own compositor

Every row is tested and compared in [both engine modes](decisions/0008-wm-execution-modes.md),
embedded and IPC. Work one row at a time. The order can change with evidence. See [status](status.md)
for what has started.

| Milestone | Done when |
|---|---|
| C01 · CI for Smithay code | CI builds, lints and tests the nested and direct features on every push. **Done**, see [testing](testing.md#compositor-in-ci). |
| C02 · Mouse and cursor | A relative mouse moves a visible cursor on every output. Client cursors show, and a paused seat leaves nothing stuck. **Done** in the guest, see [cursor](cursor.md). |
| C03 · Launching and keyboard | `spawn` works in Wadi's own host. Lua sets keyboard layout, options and repeat, and a bad value keeps the old keymap. **Done**, see [configuration](configuration.md#keyboard-layout-and-typing). |
| E01 · Neutral engine | Shared types leave the scrolling modules. Built-in WMs register in one place. Replays match exactly. Now A01, which is done, and A03 of the [redesign](#wm-redesign). |
| C04 · GPU output | The direct host renders with GLES and tracked damage. Clients can share GPU buffers. **Done** in the guest and compared with Pixman, see [GPU output](gpu-output.md). The River comparison waits for hardware. |
| C05 · Real seats | libseat acquires, pauses and releases devices. VT switching recovers. **Done** in the guest with seatd, see [seats](seats.md). logind and real hardware still need the [hardware gates](hardware-readiness.md). |
| C06 · Screen locking | [Verified in the guest](locking.md). The [lock contract](decisions/0005-backend-presentation.md) passes on both virtual heads. Real displays remain. |
| C07 · Fractional scale | A 1.6 scale is sharp in supporting clients, with correct input and hotplug. **Done** in private sessions and the guest, see [scale](scale.md). |
| C08a · Fullscreen and title bars | Fullscreen works in every host by shortcut and by app request. Apps can start a move or resize. **Done** in private sessions and the guest, see [nested host](nested.md#fullscreen-and-title-bars). |
| C08b · Screenshots | Capture tools save or copy an output or a region. Clipboard tools work without a window. **Done** in private sessions and the guest, see [nested host](nested.md#screenshots). |
| C08c · Media keys | Programs bound to keys repeat while held and work while locked. Direct shortcuts repeat too. **Done** in private sessions and the guest, see [media keys](configuration.md#media-keys). |
| C08d · Touchpad | Natural scrolling and other settings from Lua. Swipes run any action, other gestures reach apps. **Done** in private sessions and the guest, see [touchpad](configuration.md#touchpad-and-swipes). |
| C08e · Idle | Programs learn when the user is away and can lock then or before sleep. Lua starts them once per session. **Done** in private sessions and the guest, see [idle](configuration.md#locking-when-idle). |
| C08h · Displays off | Programs switch displays off and input brings them back. **Done** in the guest, see [displays](seats.md#switching-displays-off). |
| C08i · Built-in idle and lock | Wadi locks and switches displays off by itself, by time or shortcut. The password screen stays a separate program. **Done** in the guest, see [idle](configuration.md#locking-when-idle). |
| C08j · Sleep helper | A small process of our own locks before sleep and passes on stay-awake requests from D-Bus. **Done** in the guest, see [sleep](locking.md#sleep-and-d-bus). |
| C08k · Laptop lid | Closing the lid does the right thing, also with a dock or external display. **Done** in the guest with a virtual switch, see [the lid](locking.md#the-lid-and-sleep). |
| H06 · First real console | The owner runs a short trial on their own display and returns to their desktop. Passes in the guest, also with logind. **Done** on the owner's laptop in short runs with the GPU, see [the console trial](tty.md). |
| C08l · Beside another desktop | Wadi says when another desktop hears the stay-awake requests, can run privately, takes over later and appears on login screens. **Done** in the guest, see [the console](tty.md#beside-another-desktop). |
| C08g · Title bars | Apps show none by default, with a setting for them. **Done** in private sessions, see [nested host](nested.md#fullscreen-and-title-bars). |
| G01a · Setups | One name selects a whole configuration, a shortcut switches it and `local/` holds what belongs to one computer. **Done** in private sessions, see [setups](configuration.md#setups). |
| C08f · X11 apps | They open through xwayland-satellite, started by the first one. **Done** in private sessions, see [X11 apps](nested.md#x11-apps), with middle click paste, activation and [mouse capture](nested.md#games-that-capture-the-mouse) for games. |
| E02 · Typed plugin settings | A Rust plugin declares settings and commands once, checked by the compiler. Now A06 of the [redesign](#wm-redesign). |
| E03 · Restore after a WM crash | After the IPC worker is killed, the chosen WM restarts with the same workspaces, sizes, positions and focus. Repeated crashes fall back to scrolling and stop retrying. **Done** in private sessions, see [decision 9](decisions/0009-restoring-a-wm.md). |
| G01b · Plugins and installation | A name selects a plugin or setup, also a shipped one, and a command copies it. A package installs Wadi and a command that starts it. **Done** in private sessions and in the guest, see [plugins and shipped files](configuration.md#plugins-and-shipped-files) and [the console](tty.md). |
| G01 · Configuration domains | Outputs, input, rendering, WM, appearance and bindings validate separately and swap together. One setting selects a complete named setup. |
| V01 · Visual effects | Rounded corners first, then transparency, shadows and blur. Each is off by default and measured. Needs C04. [All four](effects.md) work in private sessions and the guest. |

The shipped setups start fuzzel as a launcher only until `wadi-shell` has one.
`wadi-shell` stays out of scope until C06 passes and Wadi has survived
sustained daily trials.

## WM redesign

[Decision 10](decisions/0010-standard-wm-and-layouts.md) gives Wadi a smaller engine, one
standard WM with interchangeable layouts, and optional libraries. The owner accepted it on
31 December 2026. **Only A01 and A02 are built.**

The work happens on the branch `wm-redesign` and reaches `master` once, when everything works.
Scrolling stays the default, and every step is tested in both engine modes. The owner uses
the redesign for a day after A05, A08 and A09, and for several days after A11.

| Milestone | Done when |
|---|---|
| A01 · Engine crate | The engine builds alone, with neutral types. Replays match exactly. **Done**, see [the two crates](architecture.md#where-to-start-reading) and [their cost](performance.md#the-engine-as-a-crate). |
| A02 · Canvas | A WM without our libraries passes the tests and survives a crash. What it cannot do is listed. **Done**, see [the canvas](testing.md#the-canvas) and [its list](status.md#what-a-window-manager-of-your-own-cannot-do-yet). |
| A03 · One catalog | River is tagged and removed. The host reads only the decision, and a WM is registered in one line. |
| A04 · Last resort | After a third quick failure one window at a time stays usable, instead of none. |
| A05 · Standard WM | Scrolling is a layout inside it. Replays match exactly. |
| A06 · Shared actions | One set of shortcuts loads for every layout. The compiler checks the settings of a Rust plugin. |
| A07 · Tiling | Each workspace has its own layout, which a key changes. No window gets lost. |
| A08 · Floating layout | Floating windows remember their place, maximize works everywhere, and both old copies are gone. |
| A09 · Layouts in Lua | The `main_stack` of decision 10 runs. A broken layout costs only its own workspace. |
| A10 · Your own WM | The canvas of decision 10 runs in Lua, moved with the mouse. |
| A11 · Finish | Guides work word for word, and nothing exists twice. Then the owner decides about `master`. |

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

## Nested development

S01 runs a native client on a [private Smithay output](nested.md). The
River executable remains the default. This development host has no physical
session support.

S02 [embedded scrolling](nested.md#embedded-scrolling) passed three private
Foot clients, delayed configure and focus checks. The host still lacks a
full desktop protocol set.

S03 [nested pointer tests](nested.md#pointer-input) verified button recipients,
clipped overlap, border focus and interrupted grabs. Real device routing and
parent shortcut conflicts remain unverified.

S04 [asynchronous worker](nested.md#asynchronous-worker) defaults to IPC
for the nested host. Embedded and child replays matched for scrolling and
both floating policies. Private client tests verified repaint and close
while stalled and explicit recovery. Worker cost measurements remain open.

S05 [failure handling](nested.md#failure-handling) bounds automatic recovery
to one native replacement. Queue pressure, disconnect, a suspended worker,
Lua stop and survivor input passed in disposable sessions. Embedded fatal
failures still affect the entire session.

S06 [live reload](nested.md#live-reload) shares configuration, validated
switching and rollback across IPC and embedded mode. Paired replay and
private three-client checks passed. Metadata is sampled at map or recovery.

S07 [frame pacing](nested.md#frame-pacing) uses parent frame opportunities
and tracks damage. Static and pixel-only [measurements](performance.md#nested-frame-pacing)
passed in both modes on headless Wayland. Hardware feedback, X11 fallback
and video playback remain unverified.

S08 [dialogs and menus](nested.md#dialogs-and-menus) passed private
scrolling and floating checks in IPC and embedded modes. Tests cover
remapping, delayed configure, parent loss, nested grabs, repositioning
and input recipients. Toolkit and touch coverage remain open.

S09 [private clipboard](nested.md#private-clipboard) passed two-terminal transfer, slow reader and source exit checks in both modes.

S10 [layer panels](nested.md#layer-panels) passed reservation, focus and exit checks across three policies in both modes. F09 repaints only the panel that changed. F10 adds [popups of panels](nested.md#popups-of-panels), so a bar can have menus and tooltips. F11 adds a [window list](nested.md#window-list) for bars and switchers, and F12 [workspaces](nested.md#workspaces-for-bars). F13 adds [maximize and minimize](nested.md#maximize-and-minimize) to `floating`. Blur behind panels is still missing.

S11 [session lock](nested.md#private-session-lock) passed private lock transitions and loss tests. Parent presentation timing remains a safety gap.

S12 [virtual outputs](nested.md#virtual-outputs) passed mixed-scale, drag removal and locked hotplug checks in both modes. Physical output handling remains open.

S13 [nested evaluation](nested-evaluation.md) compares three private stacks.
The original hardware deferral prompted P01–P17. See the
[current hardware review](hardware-readiness.md).

P01 [fixed-cadence workloads](workloads.md) separate capture overhead from desktop work.
P02 [cost attribution](attribution.md) identifies software rendering threads as the leading CPU cost in the private fixture.
P03 [renderer isolation](renderer-isolation.md) verified a large software GLES cost.
P05 [submission traces](submissions.md) found a client update after focus. Keep callback delivery intact.
P04 [damage measurements](repaint.md) support sparse borders for disjoint opaque tiles at buffer age one.
P06 [frame timing](frame-latency.md) separates host submission from client response. Parent presentation is still unknown.
P07 [retention](retention.md) checks resource lifetimes and prevents observed renderer handle inheritance on worker recovery.
P08 [worker measurements](worker.md) support keeping bounded asynchronous IPC and embedded mode.
P09 [performance review](performance-review.md) defers physical testing pending reliable lock presentation and independent cover-loss evidence.

P10 [lock confirmation](nested.md#private-session-lock) removes the second-redraw grant. Ordinary builds withhold the protocol. Real parent feedback remains open.
P11 [independent covers](nested.md#independent-cover-lifetime) isolates role loss and replacement on virtual heads. Physical presentation remains unverified.
P12 [sustained rendering](sustained.md) compared repeated private windows and recorded the original H01 deferral.

P13 [parent presentation traces](presentation-feedback.md) found no per-commit feedback or safe Winit route to it. Ordinary nested locking remains unavailable.

P14 [backend presentation decision](decisions/0005-backend-presentation.md) separates isolated single-output bring-up from standalone lock requirements. The experiment can precede standalone lock support.

P15 [output submission traces](output-submissions.md) explain the IPC gap through focus, geometry and buffer changes. Preserve repaint and input safety.

P16 [stability soak](stability-soak.md) completed 46 rotations over eight persistent stacks. Software memory growth needs longer independent runs.

P17 [hardware readiness review](hardware-readiness.md) defers a live H01 run until explicit authorization, an isolated target and rehearsed recovery. Keep River as the working reference.

## Hardware development

[H00](virtual-lab.md) verified two disposable Arch QEMU/KVM boots,
virtual display pixels and independent recovery without guest graphics.

[H01](direct-output.md) displayed a native SHM client on one virtual
DRM/KMS output, including repaint, unmap, remap and exit. The optional
single-client host keeps input and locking unavailable.

[H02](virtual-input.md) connected virtual libinput devices to the
multi-client Smithay host and tested interrupted input and recovery.
The guest uses explicit activation commands. Real session revocation
and switching remain open.

[H03](virtual-outputs.md) verified live guest connector changes, rotated
and scaled output, retirement of pending frames and zero-output recovery
in both modes. Direct locking and physical refresh remain unverified.

[H04](virtual-resume.md) verified guest seat reactivation, delayed
completion handling, inactive unplug and client recovery in both modes.
Lock coverage remains confined to the private nested fixture.

[H05](daily-driver-trials.md) rehearsed recovery in the guest and compared
private workloads. It defers standalone daily use. Physical H01–H05
acceptance remains separate.

## River milestone review

**Ready for owner review as a River candidate.** Keep scrolling as the
default and recovery policy. The interchangeable policies passed the
private River 0.5.2 suite. Hardware, sustained workloads and power remain
unverified. See the [boundary decision](decisions/0004-scrolling-contract.md).

| Milestone | Evidence |
|---|---|
| R01 · Scrolling contract | [River interactions](testing.md#scrolling-contract) map to repeatable scenarios. |
| R02 · Baseline | [Replay](testing.md#scrolling-replay) and [native benchmark](performance.md#r02-native-baseline) fix inputs, clips and expected geometry. |
| R03 · Decisions | [Validation tests](../tests/decisions.rs) cover atomic rejection and 5,000 lifecycle steps including zero outputs. |
| R04 · Scrolling actions | [Desktop tests](../tests/desktop.rs) cover ordered edits, sizing, transfers and stale drags. |
| R05 · Rust engine | [Replay](../tests/scrolling_replay.rs) checks accepted stack, focus, targets and frames. |
| R06 · River input | [Private suite](testing.md#private-integration-session) checks focus requests, output changes and lock interruption. |
| R07 · Presentation | [Scene](../src/river/scene.rs) applies validated stacking and visibility. Pixel checks exercise clipping and overlap. |
| R08 · Descriptors | [Catalog tests](../tests/descriptors.rs) validate schemas and typed commands independently of construction. |
| R09 · Rust floating | The [public Rust example](../examples/floating_rust/mod.rs) passes the three-window fixture and snapping boundaries. |
| R10 · Recovery | [Quarantine replay](../tests/recovery.rs) retains late arrivals and retires closed clients. The private suite checks the recovery chord and lock suppression. |
| R11 · Replacement | [Atomic trials](../tests/replacement.rs) keep accepted state and bindings on failure. |
| R12 · Lua selection | [CLI matrix](../tests/cli.rs) checks both floating IDs, computed options, unsupported actions and forged selections. |
| R13 · Lua policy | [Adapter tests](../src/active/tests.rs) preserve full-width IDs and contain invalid decisions, loops and memory faults in timed tests. |
| R14 · Parity | [Paired replay](testing.md#floating-parity-and-reload) compares both implementations. Settings preserve positions. Replacing source resets private history. |
| R15 · Editor support | [LuaLS 3.19.1](testing.md#luals-settings) completed both factories and diagnosed unknown fields. Refresh explicitly after schema edits. |
| R16 · Real clients | [Screenshots and input records](testing.md#live-floating-clients) show both survivors reachable after unplug, recovery and handoff. |
| R17 · Costs | [Measurements](performance.md#r17-river-evaluation) show no recurring native allocations in the tested sweeps. Validation overhead, Lua allocations and higher Wadi process memory remain open. |

Use the [disposable trial](floating.md#configure-the-example) or the private
suite before any personal session. Super+Ctrl+Shift+Escape rebuilds
scrolling when Wadi is responsive and unlocked. This can discard private
placement history. Super+Shift+Escape releases management and leaves River
running. Avoid handoff under lock. Review the [recovery limits](configuration.md#native-recovery)
before testing failures.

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
