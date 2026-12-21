# 1. Block on Wayland and a signal pipe

**Accepted.** A single thread owns the Wayland queue and policy. The
runtime uses rustix poll for two descriptors, the Wayland connection and
a signal-hook self-pipe. A quiet desktop has no timeout.

River requires ordered replies to management and rendering sequences.
A single owner can read events, mutate policy and queue the corresponding
finish without locking. A plain blocking dispatch alone would leave
SIGTERM, SIGHUP and child exits waiting for another Wayland event.

The loop drains pending events, tries to flush and prepares a Wayland read
before polling. An already queued event restarts dispatch. A full output
buffer adds write interest only until the next successful flush. The read
guard is consumed on socket input or dropped on other wake-ups. SIGCHLD
prompts nonblocking waits on tracked children. SIGINT and SIGTERM request
a manager handoff. The compositor and applications remain alive.

The poll timeout is the earlier of the next motion sample and the next
repeat of a held shortcut. A timeout requests a manage sequence. While
waiting, neither timer wakes the loop and a reload can share that request.
At manage start Wadi has received pending releases and `stop_repeat` events.
It can still cancel a due repeat. Otherwise it performs at most one action
and schedules the next from the current time, skipping missed intervals.
An action that no longer changes the layout disarms repeat at the edge.

[calloop](https://docs.rs/calloop/) offers dynamic event sources and timers.
With two fixed descriptors and one optional deadline, direct polling keeps
the control flow short. rustix already belongs to the Wayland dependency
tree. signal-hook avoids hand-written signal handlers or a blocked signal
mask inherited by child processes.

The trade-off is that a slow callback, filesystem or process launch can
delay later input. Wadi defers observers, configuration reads and external
launches until after a flush. Lua hooks bound script instructions, with
limits [documented separately](../configuration.md). Measure stalls before
moving work to threads. Reconsider calloop if runtime control introduces
dynamic client sockets or independently scheduled sources.

Use the [headless suite](../testing.md) to check shutdown, reload and reaping.
The [idle measurements](../performance.md) cover both empty and occupied
desktops.
