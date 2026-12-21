# 3. Keep target geometry separate from presentation

**Accepted.** Layout emits stable slots. Window size proposals use those
targets. Each render samples any pending translation and fits the client's
reported content into the sampled slot. Position animation defaults off.

A terminal can round its content to whole cells. Feeding the smaller reply
back into a half-width column would move its neighbors and could provoke
more configure traffic. Wadi centers smaller content, clips overflow and
hides empty intersections. A zero-size outer clip would disable clipping.
[River's management and rendering rules](../protocols.md) also permit a
client to report a size change without a new management sequence.

Only a move between equal-size slots of the same window, mode, border and
work area can animate. At least one endpoint must intersect the work area.
An interruption samples the previous position at the new start time.
Wadi snaps for size changes, new windows and pointer operations. Fullscreen
geometry belongs to River.

Grabbing a moving window is a special case. The pointer targets the last
frame sent to River. Recompute that sample using its original timestamp,
so time spent waiting for input cannot advance the window on button-down.
Detaching a clipped tile can shift it to fit the work area. Apply River's
cumulative pointer deltas from the resulting position. The same timestamp
determines the next frame deadline, so the runtime stores one instant
for all moving windows.

The tested protocols expose no general frame clock for moving application
nodes. A render with unfinished motion arms a single deadline about 16.67 ms
later. An incoming management sequence consumes it. If the deadline expires
first, the runtime requests one management sequence and waits. There is
no backlog of timer events and no motion timer at rest.

A deadline cannot synchronize presentation with a monitor. Repeated client
resizes can also delay the next render. Leave position animation opt-in
until [frame measurements](../performance.md) on real outputs justify a
different default. Test interruptions and the final quiet interval in
[headless River](../testing.md).
