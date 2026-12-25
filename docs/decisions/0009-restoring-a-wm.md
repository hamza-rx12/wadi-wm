# 9. Restore the WM from state it saves itself

**Implemented on 25 December 2026 as E03.** After a WM failure in Wadi's own
compositor, the same WM returns with the same arrangement.

## Design

- **The WM saves, the host stores.** After each decision a policy writes its
  private state as bytes. The host keeps the last accepted copy and never
  reads it, so it stays free of any layout.
- **Restore exactly, then replay.** The host also keeps the windows, outputs
  and decision that belong to that state, and the ordered changes since. The
  new policy must accept a state that matches those facts exactly. The changes
  then take the normal path. A plugin needs no code to merge old and new.
- **Copy only when needed.** The host copies its facts on the first window or
  output change after a decision. Focus and motion never cause a copy.
- **State is untrusted.** Every value is checked. The result must also pass the
  usual decision checks. Anything unfit means a fresh start of the same WM.
- **Two restarts, then stop.** See [failure handling](../nested.md#failure-handling).

A plugin opts in. Rust plugins implement `save` and `restore` on `Policy`, with
helpers in `wadi::wm::state`. Lua plugins return a `state` table, as they
already did for reloads. Without either, a crash costs the arrangement only.

## Alternatives

- Rebuilding from the last window rectangles would need no plugin support. It
  cannot recover hidden workspaces, size preferences or scrolling.
- Replaying every event since startup would grow without limit and could
  repeat the crash.
- Using serde in the library would add a dependency to the default build for
  about 60 lines of code.

## Evidence

Generated sequences saved and rebuilt scrolling and the Rust floating example
at random points, 300 runs of up to 400 events. Every later decision matched
an engine that was never replaced. Damaged state was refused or gave a valid
decision, for every value of every byte.

`scripts/nested.py --restore` kills real workers in private sessions with two
outputs. The picture after the crash equals the one before for scrolling, Rust
floating and Lua floating. It also covers a drag, a window that closes during
the outage, a failing plugin command, a plugin that always fails and a crash
loop. Both modes run it, but only IPC can lose a process.

Median cost per drag event in a release build, before and after:

| WM | Windows | Embedded | IPC round trip |
|---|---:|---:|---:|
| Scrolling | 3 | 0.43 → 0.53 µs | 9.6 → 9.7 µs |
| Scrolling | 20 | 1.1 → 1.8 µs | 15 → 19 µs |
| Rust floating | 20 | 1.2 → 1.6 µs | 13.6 → 14.1 µs |
| Lua floating | 20 | 401 → 412 µs | 418 → 427 µs |

These are single runs on a desktop in use, so treat small differences as
noise. A 120 Hz frame lasts 8,300 µs.

## Limits

- Embedded mode restores after an error from the WM. A panic, an abort or an
  endless loop in Rust code still takes the compositor and every app with it.
- Neither mode survives a crash of the compositor.
- The configuration is read again from disk. If it has an error at that
  moment, default scrolling starts.
- An event that reliably crashes the WM, such as opening a certain window, is
  replayed once and then leads to default scrolling.
