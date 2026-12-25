# 5. Separate display bring-up from lock confirmation

**Update:** [C06](../locking.md) implements this contract in the guest.

**P14 decision after [P13](../presentation-feedback.md).** Keep Winit
for development. Keep ordinary nested locking unavailable. Evaluate
physical presentation on the future direct backend. A dedicated
experiment with no sensitive content can test scanout before Wadi offers
locking. **H01 is still deferred.** This decision authorizes no hardware
work and adds no backend or protocol implementation.

## Two different acceptance decisions

| Decision | What would permit it | Reasons to stop |
|---|---|---|
| H01 single-output experiment | P17 review, explicit owner authorization, a designated disposable target isolated from the personal session, no sensitive clients, locking unavailable, a tested independent way back to a working session | Uncertain seat or device ownership, unexpected outputs, inability to recover or release resources, or any dependence on a working lock |
| Offer standalone locking | Verified completion and opaque coverage on every active output, safe loss and recovery, correct input isolation and protocol lifetime through the cases below | Ambiguous completion, unknown plane contents, unsupported hardware paths, or any exposure during transitions |

For H01, record the device and driver, output routing, submitted test
pattern, matching completion, visible result and clean release. Exercise
failed acquisition and repeated startup. Keep emergency exit independent
of the WM worker. Stopping management must never terminate the session.
Success here proves only the tested display path. Keep River available
and leave login configuration alone.

## Why retain Winit?

Winit exercises real nested clients, policy recovery and input cheaply.
P13 found no supported way to obtain per-commit feedback through its
current public API. A fork or separate Wayland client backend would
add ownership and dispatch work without establishing physical output
coverage. A private screenshot remains useful for testing the lock state
machine. It cannot secure the parent session. River owns its own locks.

## What the direct backend could prove

Source review only, against Smithay 0.7.1 in Cargo.lock. Wadi currently
enables the Winit backend in [Cargo.toml](../../Cargo.toml). The paths
below are relative to Smithay’s `src/backend/drm/`.

1. Synchronize rendering when required. In `compositor/mod.rs:2420–2466`,
   `queue_frame(data)` can hold a replacement behind an in-flight frame.
   A later enqueue can replace that waiting frame. Success alone cannot
   identify the buffer on screen. An empty frame proves nothing new.
2. `submit` and `handle_flip` at lines 2530–2566 request an event and
   retain pending data on success. The [Linux DRM UAPI](https://docs.kernel.org/gpu/drm-uapi.html)
   specifies a flip completion per included display controller (CRTC)
   for atomic commits requesting events. A connector is a display route.
   Multiple connectors can share a controller. Track the actual routing.
3. `device/mod.rs:493–557` translates a page flip into Smithay’s
   `DrmEvent::VBlank(crtc)`. Metadata includes time and sequence.
   The [kernel KMS documentation](https://docs.kernel.org/gpu/drm-kms.html)
   describes synthetic events on configurations without vblank support.
   Check the actual driver and pipeline before treating a completion as
   evidence of display. A generic refresh tick or render fence is insufficient.
4. On a matching event, `frame_submitted()` at
   `compositor/mod.rs:2598–2614` retires the pending frame and may submit
   a waiting successor. It can return the retired frame's data, no data,
   or an error, including failure to submit that successor. Only a
   successful unambiguous match can contribute evidence.

**The hard case is a late flip after reset.** Smithay returns data from
its pending slot. The event itself carries no Wadi commit ID. Device
pause and activation (`device/mod.rs:413–482`) do not establish that the
event queue is empty. If an old event reaches a newly populated slot on
the same controller, even a fresh generation tag in that slot can appear
valid. Rejecting old tags alone cannot solve this.

Start with one event-producing submission in flight per controller and
one owner of display events. Account for all prior flips, including
ordinary frames, before reusing a route. If completion becomes ambiguous,
quarantine the route. Resume only after proving the old stream has drained
or obtaining a genuinely independent event source with the old source
retired. Re-registering the same descriptor alone is insufficient.
If neither boundary can be proven, leave locking unsupported.

## Contract for any future backend

The host owns the decision in its event loop. Neither policy, worker,
Lua nor a client may assert completion. The [session lock protocol](https://wayland.app/protocols/ext-session-lock-v1)
requires a new locked frame on every output and no possible visibility of
sensitive normal content before sending `locked`.

- **Acquire.** Isolate input and stop scheduling normal content. Retire
  earlier work in order. Snapshot the owner, acquisition, device lifetime,
  routing generation and active heads. Require a nonempty, known set.
- **Cover.** Start with opaque black over every pixel. Allow only valid
  lock surfaces above it. Account for cursor, overlay and direct scanout
  planes. Disable or replace stale planes in the same verified transition.
  A black primary plane alone cannot hide an old overlay.
- **Confirm.** Associate each submission with that snapshot, its controller,
  covered heads and a unique local serial. Count only matching completed
  locked work with no intervening unsafe successor. Recheck the entire
  current set before granting exactly once. A timeout can end an attempt,
  never certify it. Decline unsupported requests before acquisition.
  A controller that Wadi itself disabled counts as covered from the moment
  the kernel accepted that change until its next frame, which is drawn under
  the lock. It sends no completion to wait for.
- **Maintain.** While locked, keep normal clients isolated even on worker
  failure or locker death. Replace lost covers with opaque fallback.
  Invalidate evidence on topology, mode or device changes. Keep new or
  resumed outputs disabled until safe content can be shown from their
  first frame. Only a valid unlock may restore the normal scene.

## Acceptance sequences for the future implementation

These are test specifications. No DRM tests ran in P14.

| Sequence | Required observation |
|---|---|
| Ordinary A pending, lock B queued, B replaced by C | A retires without granting. B contributes nothing. Only a verified C may count. |
| Two controllers complete in reverse order, then duplicate event | Wait for both. Grant once. Never advance a different pending frame on a stray event. |
| One controller drives two connectors | Verify both routes and plane coverage. Do not wait for two copies of one event. |
| Discard, empty frame, missing event, failed commit or successor error | No positive evidence. Maintain isolation during recovery. No periodic idle polling. |
| Pause with A pending, resume on reused controller, late A event | No new submission on an ambiguous stream. Prove isolation before accepting any new result. |
| Unplug, zero outputs, reconnect or mode change while pending | Rebuild the active set and require fresh coverage. Never grant on an empty set. |
| Old overlay remains, locker exits, worker stalls or device is lost | No exposed normal pixels or input. No implicit unlock. Revalidate on return. |

### Rechecked in P14

With the ordinary release, `scripts/nested.py --mode MODE --lock-unavailable`
passed for IPC and embedded. With `nested-fixture`, run each mode with
`--locking`, `--covers` and `--outputs` separately using the
[private setup](../nested.md#private-session-lock). All 22 fixture checks passed. They exercise
the existing observer, cover loss and virtual topology. Physical
completion, event boundaries after reset and recovery remain unverified.
