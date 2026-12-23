"""Exercise the sampler without an inherited display or a compositor."""
from contextlib import redirect_stdout
from io import StringIO
import json
import os
import time
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import workloads


class Sampler(unittest.TestCase):
    def sample(self, burn, capture=False):
        lab = SimpleNamespace(pids=[os.getpid()], mode="river")
        output = StringIO()

        def step(_):
            deadline = time.process_time() + burn
            while time.process_time() < deadline:
                pass

        with patch.object(workloads, "row", return_value=b"x"), redirect_stdout(output):
            workloads.measure(lab, "control", capture, step, lambda data, i: data == b"x", 5, .06)
        return json.loads(output.getvalue())

    def test_missed_observation_does_not_drop_next_action(self):
        lab = SimpleNamespace(pids=[os.getpid()], mode="river")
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
