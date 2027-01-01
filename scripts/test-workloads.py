"""Exercise the sampler without an inherited display or a compositor."""
from contextlib import redirect_stdout
from io import StringIO
import json
import os
from pathlib import Path
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import sustained
import workloads
from sustained_report import observations, report
from soak_report import timeline
from frames import reasons
from latency import actions, stages
from isolation import identity
from profile_report import windows


class Sampler(unittest.TestCase):
    def test_soak_requires_matched_stacks_and_teardown(self):
        events = [dict(event=kind, name=str(i), index=0)
                  for i in range(8) for kind in ("start", "settled")]
        events += [dict(event="finished", rounds=1), dict(event="teardown", stacks=8)]
        self.assertEqual(len(timeline(map(json.dumps, events))[1]), 8)
        with self.assertRaisesRegex(ValueError, "teardown"):
            timeline(map(json.dumps, events[:-1]))
        with self.assertRaisesRegex(ValueError, "unmatched"):
            timeline(map(json.dumps, events[:1] + events[2:4] + events[1:2] + events[4:]))

    def test_sustained_windows_keep_observers_and_modes_separate(self):
        tags = dict(mode="ipc", forced=False, ordinary=True, round=0)
        rows = [dict(tags, phase=phase, capture=capture, count=3, counters=[],
                     cpu_ms=[90 if capture else 6], missed=1, observed_ms=[3, 7])
                for phase in ("empty", "updates") for capture in (False, True)]
        idle = dict(tags, phase="settled", pss=23.5, fds=[30, 4], idle_ticks=0, swaps=None)
        result, = report(map(json.dumps, rows + [idle]))
        self.assertEqual(result[5:11], (3, 2, "", 1, 5, 7))
        with self.assertRaisesRegex(ValueError, "incomplete"):
            list(report(map(json.dumps, rows)))
        with self.assertRaisesRegex(ValueError, "duplicate"):
            list(report(map(json.dumps, rows + [rows[0], idle])))
        with self.assertRaisesRegex(ValueError, "mixed"):
            list(report(map(json.dumps, rows + [dict(idle, forced=True)])))

    def test_settled_excludes_only_the_metrics_query_wake(self):
        lab = SimpleNamespace(mode="ipc", ordinary=False, pids=[os.getpid()],
                              observer=SimpleNamespace(info={}))
        output = StringIO()
        with patch.object(sustained.time, "sleep"), redirect_stdout(output), \
                patch.object(sustained, "counters", side_effect=[(8, 0, 1, 2), (11, 0, 2, 2)]):
            sustained.settled(lab)
        row = json.loads(output.getvalue())
        self.assertEqual((row["idle_wakes"], row["idle_redraws"], row["swaps"]), (2, 1, 0))

    def test_screenshot_percentiles_separate_phases_and_renderers(self):
        def records(index, renderer):
            tags = dict(mode="ipc", forced=False, ordinary=False, round=index,
                        actual_parent="parent", renderer={"GL Renderer": renderer})
            for phase in ("empty", "static", "updates", "focus", "scroll", "resize",
                          "churn", "drag", "outputs", "interrupt"):
                for capture in (False, True):
                    samples = [] if phase == "resize" else list(range(1, 51))
                    yield dict(tags, phase=phase, capture=capture, count=50,
                               counters=[100, 0, 90, 80] if capture else [4, 0, 3, 2],
                               cpu_ms=[0], missed=50-len(samples) if capture else None,
                               observed_ms=samples if capture else [])
            yield dict(tags, phase="settled", pss=10, fds=[30, 4], idle_ticks=0, swaps=0)

        rows = [*records(0, "A"), *records(1, "A"), *records(2, "B")]
        common = next(report(map(json.dumps, rows)))
        self.assertEqual((common.wakes, common.redraws, common.swaps), (24, 18, 12))
        result = list(observations(map(json.dumps, rows)))
        self.assertEqual(len(result), 6)
        self.assertEqual(result[0][3:], ("A", "focus", 100, 0, 25.5, 48, 50))
        self.assertEqual(result[2][3:], ("A", "resize", 0, 100, "", "", ""))
        self.assertEqual(result[3][3:6], ("B", "focus", 50))
        with self.assertRaisesRegex(ValueError, "incomplete"):
            list(observations(map(json.dumps, rows[:-1])))
        # Aggregate totals would hide offsetting errors in individual phases.
        focus, resize = [r for r in rows if r.get("capture") and
                         r["phase"] in ("focus", "resize")][:2]
        resize["observed_ms"].append(focus["observed_ms"].pop())
        with self.assertRaisesRegex(ValueError, "unmatched observations"):
            list(observations(map(json.dumps, rows)))

    def test_ordinary_does_not_request_fixture_counters(self):
        self.assertEqual(workloads.counters(SimpleNamespace(ordinary=True, mode="ipc")), ())

    def test_frames_stay_with_their_input_and_configure(self):
        key = ["0", "35", "1"]
        groups = list(actions([(1, "input", key), (2, "input", key),
                               (3, "configure", ["1", "41"]), (4, "ack", ["40"]),
                               (5, "commit", ["1", "true", "1"]), (6, "swap", []),
                               (7, "ack", ["41"]), (8, "commit", ["2", "true", "1"]),
                               (9, "commit", ["1", "true", "1"]), (10, "swap", [])]))
        self.assertEqual([g[0] for g in groups], ["focus", "scroll"])
        self.assertNotIn("swap", stages(groups[0][1]))
        sample = stages(groups[1][1])
        self.assertEqual((sample["swap"], sample["client"], sample["client_swap"]),
                         (.004, .007, .008))

    def test_ack_alone_does_not_explain_a_swap(self):
        counts = reasons([(1, "focus", []), (2, "swap", []), (3, "ack", ["8"]),
                          (4, "swap", []), (5, "commit", ["1", "false", "0"]),
                          (6, "commit", ["1", "true", "1"]), (7, "swap", [])])
        self.assertEqual(counts["swap-focus"], 1)
        self.assertEqual(counts["swap-unclassified"], 1)
        self.assertEqual(counts["swap-buffer"], 1)

    def test_renderer_requires_context_evidence(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "parent").write_text("Creating pixman renderer\n")
            log = root / "renderer"
            log.write_text("renderer-probe EGL Version: (1, 5)\n")
            with self.assertRaisesRegex(RuntimeError, "missing GL Renderer"):
                identity(root, "ipc", "pixman")
            with log.open("a") as out:
                out.write('renderer-probe GL Version: "ES 3.2"\n'
                          'renderer-probe GL Vendor: "Mesa"\n'
                          'renderer-probe GL Renderer: "llvmpipe"\n')
            parent, child = identity(root, "embedded", "pixman")
            self.assertEqual((parent, child["GL Renderer"]), ("pixman", "llvmpipe"))

    def test_profile_only_matching_process_and_time_window(self):
        phase = dict(start=10, seconds=2, pids=[41, 42])
        samples = [dict(sample=t, pid=pid, frames=[symbol]) for t, pid, symbol in (
            (9, 41, "warmup"), (10, 41, "host"), (11, 42, "worker"),
            (11, 43, "unrelated"), (12, 41, "verification"))]
        self.assertEqual(windows([phase, *samples]), [(phase, [["host"], ["worker"]])])

    def sample(self, burn, capture=False):
        lab = SimpleNamespace(pids=[os.getpid()], mode="control")
        output = StringIO()

        def step(_):
            deadline = time.process_time() + burn
            while time.process_time() < deadline:
                pass

        with patch.object(workloads, "row", return_value=b"x"), redirect_stdout(output):
            workloads.measure(lab, "control", capture, step, lambda data, i: data == b"x", 5, .06)
        return json.loads(output.getvalue())

    def test_missed_observation_does_not_drop_next_action(self):
        lab = SimpleNamespace(pids=[os.getpid()], mode="control")
        sent, output = [], StringIO()
        with patch.object(workloads, "row", return_value=b"x"), redirect_stdout(output):
            workloads.measure(lab, "slow", True, sent.append, lambda data, i: i == 1, 2, .005)
        result = json.loads(output.getvalue())
        self.assertEqual(sent, [0, 1])
        self.assertEqual(result["missed"], 1)
        self.assertEqual(len(result["observed_ms"]), 1)

    def test_detect_controlled_cost(self):
        idle = self.sample(0)
        loaded = self.sample(.025)
        print("control CPU ms per slot", idle["ms_per_input"], loaded["ms_per_input"])
        self.assertGreater(loaded["ms_per_input"] - idle["ms_per_input"], 15)
        self.assertIsNone(loaded["missed"])
        self.assertEqual(self.sample(0, True)["missed"], 0)


if __name__ == "__main__":
    unittest.main()
