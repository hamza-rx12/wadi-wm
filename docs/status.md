# Wadi status

**P14 architecture review complete. H01 deferred.** River remains the default build and reference
compositor. Wadi's optional Smithay host runs inside another compositor.
No physical session has been validated.

**Next proposed investigation** — P15 will trace why IPC submitted
17–20 frames for the same five output changes that took 10 in embedded
mode. Compare policy replies, client commits and damage before deciding
whether any submissions can be skipped. Hardware experiments need
P17 review, an isolated target, independent recovery and separate authorization.

## Open problems in priority order

| Problem | Current evidence and impact | Next check |
|---|---|---|
| 1. Lock confirmation blocks standalone use | Ordinary nested builds withhold the lock protocol. A successful swap can leave the previous frame visible. The private observer checks black pixels on a single parent framebuffer. | For a direct backend, prove flip identity across resets and opaque coverage across all planes and heads. See [P14](decisions/0005-backend-presentation.md). |
| 2. Direct hardware support remains unverified | The parent handles displays and input. The render-only GPU tests leave DRM/KMS, libinput, session switching, hotplug, suspend and device recovery untested. | Evaluate the [isolated experiment criteria](decisions/0005-backend-presentation.md#two-different-acceptance-decisions) at P17. Keep locking disabled for initial bring-up. |
| 3. Software rendering costs much more CPU | Both nested modes used 80–85 CPU ms/action on llvmpipe versus 2.9–3.8 on Radeon. Automatic selection can fall back to software. | Verify the actual renderer when investigating slowdowns. Repeat the [paired renderer control](renderer-isolation.md) after backend changes. |
| 4. IPC submits more frames during output changes | Five virtual output changes produced 17–20 swaps with IPC and 10 with embedded management. The cause and how many swaps are avoidable remain open. | Trace policy replies, client commits and damage for the same sequence before suppressing any redraw. |
| 5. Long-term stability remains unverified | Descriptor counts stayed flat over three windows. Settled software PSS rose by about 5 MiB. These samples cannot establish a leak or rule one out. | Repeat application and output churn over hours. Track settled PSS, descriptors, idle work and recovery across fresh sessions. |

## Verified progress

- **P14** — [Backend decision](decisions/0005-backend-presentation.md)
  separates a disposable display test from standalone lock support.
  Retain Winit for nested work. Smithay’s page-flip event lacks a Wadi
  submission ID, so late events across resets need explicit handling.
- **P13** (`2490664`) — [Parent traces](presentation-feedback.md) showed Mesa binding
  the presentation protocol but no requests for individual frame feedback
  in four ordinary runs. Winit lacks a safe API for that evidence.
  The ordinary protocol remains withheld.
- **P12** (`8466d85`) — [Repeated rendering](sustained.md) covered 27 private
  windows. All settled samples recorded zero CPU ticks. Instrumented nested
  hosts submitted no idle frames. Both IPC stacks recovered once under
  cover and finished two further windows. River used 2.1–2.7 CPU ms/action
  on the common mix. Different compositor stacks limit direct comparison.
- **P11** (`bcf2658`) — [Independent cover tests](nested.md#independent-cover-lifetime)
  verified role replacement and black fallback on virtual heads.
- **P10** (`e73b58f`) — Removed the lock grant based on a second redraw.
  The private observer remains a test fixture.

The [roadmap](roadmap.md) tracks wider milestones and [River issues](roadmap.md#known-issues-and-next-trials).
On River 0.5.2, use reload while locked because [manager replacement](protocols.md#replacing-the-manager)
can miss the initial lock notification.

## Keeping this file current

Update this snapshot in the same commit as each advance, new problem,
resolution or priority change. Give the evidence, impact and next check.
Distinguish proposed work from work underway. Move resolved items out of
the open list and link their verification. Keep recent results here and
detailed measurements in the linked reports.

Git preserves each snapshot. Use `git log --oneline -- docs/status.md`
to find changes and `git show <revision>:docs/status.md` to read the state
at any revision from this file's introduction onward.
