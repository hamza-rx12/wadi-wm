# P17 · Hardware readiness review

**Defer a live H01 run.** The next useful experiment is a single
dedicated DRM/KMS output. The owner has not designated an isolated
target or authorized a hardware session. Recovery on that target has
not been demonstrated. No further Winit changes are required to decide
whether to run this experiment.

This review covers the nested work through P16 (`600141b`). The
[backend decision](decisions/0005-backend-presentation.md) separates
learning how to display a harmless test client from securing a desktop.
Ordinary nested locking remains unavailable. Keep locking unavailable
during initial hardware bring-up too.

## What transfers to a direct backend?

| Question | Evidence | What remains open |
|---|---|---|
| Can Wadi confirm presentation? | [P13](presentation-feedback.md) observed frame pacing without commit feedback. [P14](decisions/0005-backend-presentation.md) identified a candidate direct completion path. | Match a real flip to one submitted frame and controller. Rule out stale events after reset before relying on that path for locking. |
| Can covers fail independently? | [P11](nested.md#independent-cover-lifetime) verified role loss, replacement and opaque fallback on virtual heads. | Shared parent pixels cannot establish independent scanout, safe plane retirement or coverage during physical reconnect. |
| Is rendering cost understood? | [P16](stability-soak.md) measured median common CPU costs of 2.94–3.24 ms/action on Radeon and 78.67–78.82 on llvmpipe. [P15](output-submissions.md) explained the extra IPC output swaps. | Measure the direct renderer and driver separately. Keep the existing input and redraw rules. Nested timings do not predict energy or physical latency. |
| Does state accumulate? | Eight stacks completed 46 rotations with constant FD counts and no retained client entries in fixture snapshots. Software fixture PSS ended 4–5 MiB above startup. | Repeat under varied workloads. One two-hour run cannot resolve slower growth. |
| Can failures be contained? | Both IPC fixtures recovered once under cover. [Recovery is bounded](nested.md#failure-handling). A second automatic restart is unavailable. | Worker recovery cannot restore a lost seat, hung display controller or failed host. Require an independent exit path. |

## Before touching a display

Record the following in the future H01 run log. All rows must pass for
a live run. P17 performed a document and test-evidence review only.

| Gate | Observable pass condition | P17 status |
|---|---|---|
| Scope | Explicit H01 approval identifies one disposable machine or separate test session, seat, GPU, connector and intended mode. | Awaiting owner decision |
| Isolation | No shared active personal seat or display device. Only a disposable config, private sockets and a non-sensitive native test client. No change to permissions, login manager or default session. | Target unknown |
| Recovery | From outside the test compositor, the operator can stop a harmless test process, retain access and return to a known working environment. Record the exact target-specific steps and a bounded timeout before launch. | Rehearsal pending |
| Implementation | Review the chosen session provider, device lifetime and minimum Smithay features. Test failed acquisition and release, explicit test-host exit and worker stop separately. Verify the normal build and nested regression suite still pass. | Future H01 work |

Prefer a disposable machine. A second window inside the personal session
does not provide isolation. If the device or recovery route cannot be
identified unambiguously, leave physical access untested. An authorized
H01 can still exercise acquisition failures and state transitions offline.

## Proposed H01 run and rollback

1. Record the working baseline, driver, connector routing, current mode,
   test process identity, dedicated recovery channel and agreed abort
   deadline. Preserve the existing River setup. Keep recovery independent
   of test input bindings, policy replies and the experimental display.
2. Launch only the opt-in host on the approved target. Reject unexpected
   devices or routes. Show a distinctive test pattern and one native
   client. Record the renderer, submitted frame, matching completion and
   visible pixels separately. Exercise mode negotiation where supported.
   A successful queue call alone does not pass.
3. Use the explicit host exit. Confirm the test client disconnects,
   all owned processes and sockets disappear, device access is released
   and the baseline environment works again. Repeat startup and clean
   shutdown at least once. Record failures and skipped checks separately.
4. On unexpected output changes, missing completion, black or stale
   content, loss of control or a missed deadline, stop the trial. Use
   the rehearsed independent channel to end only the identified test host
   if normal exit fails. Confirm release and return to the baseline before
   any retry. If recovery fails, use the designated machine's recovery
   procedure and leave the experiment blocked. Never terminate a personal
   compositor or install a replacement session as a recovery step.

H01 success would establish one display path. Multi-head presentation,
physical input, lock confirmation, device loss, session switching, suspend,
resume and power require separate evidence. No daily-use recommendation
follows from this review.
