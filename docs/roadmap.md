# Acceptance milestones

Each row is a verification gate. Keep the default branch suitable for testing
and keep experimental work away from a personal session.

| Stage | Evidence required |
|---|---|
| 0. Feasibility | Compare installed and upstream XML, probe a private registry, document transactions and limits. Done on River 0.5.2. |
| 1. Tooling | Stable Cargo checks on CI and locally, locked dependencies and contribution instructions. Configured, local checks passed. Remote run pending. |
| 2–4. First WM | Discover versions, refuse duplicate ownership, manage real windows and seats, focus and close with keys, survive removal. Passed in a private session. |
| 5–6. Scrolling | Test insertion, removal, focus, resizing and clipping in isolation, then drive more columns than fit on a headless display. Passed with pixel checks. |
| 7. Configuration | Run without a file, validate XDG Lua settings and bindings, diagnose malformed input. Passed, including failed reload. |
| 8. Window modes | Verify stacks, moving between columns, fullscreen restoration, floating and pointer operations. Passed headless with virtual input. Physical pointer testing pending. |
| 9. Desktops | Independent workspace offsets and output transfers, no stranded windows after unplug or replug. Passed simulation and headless output disable and re-enable. Physical hardware pending. |
| 10. Motion | Interruptible timed movement, no idle timers, measured pacing. Position animation passed interruption and idle checks. Real display pacing and gestures pending. |
| 11. Scripting | Atomic reload, instruction-limited callbacks, custom modules, metadata rules and lifecycle observers passed headless. Add IPC only for a demonstrated need. |
| 12. Readiness | Repeatable latency, allocation, memory and wake-up baselines, long stress runs, real mixed-DPI, lock, sleep and recovery trials. [First baselines](performance.md) and [stress results](testing.md) available. Panel focus and lock passed headless. Mixed termination has a known intermittent client failure. |

Bring independent geometry into the first WM if it avoids a disposable tiler.
Test reload alongside configuration where possible. A successful headless run
doesn't establish daily-driver readiness.
