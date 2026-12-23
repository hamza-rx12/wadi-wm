"""Join timed workload windows with user-cycle samples on the monotonic clock."""
import argparse
from collections import Counter, defaultdict
import csv
import json
import sys


def windows(records):
    phases = []
    for record in records:
        if "sample" not in record:
            phases.append((record, []))
            continue
        for phase, samples in reversed(phases):
            if phase["start"] <= record["sample"]:
                if (record["pid"] in phase["pids"]
                        and record["sample"] < phase["start"] + phase["seconds"]):
                    samples.append(record["frames"])
                break
    return phases


def key(phase):
    return phase["mode"], phase["policy"], phase["phase"]


def read(path):
    with open(path) as stream:
        return windows(map(json.loads, stream))


def main(sample_path, control_path):
    controls = {key(r): r for r, _ in read(control_path)}
    if not controls or any(r["profiled"] for r in controls.values()):
        raise ValueError("expected unprofiled controls")
    output = csv.writer(sys.stdout, lineterminator="\n")
    output.writerow(("mode", "policy", "phase", "slots", "control_ms", "sampled_ms",
                     "parent_ms", "host_ms", "worker_ms", "main_ms", "llvmpipe_ms",
                     "foot_ms", "dispatch_ms", "clients_ms", "policy_ms", "render_ms",
                     "damage_ms", "draw_ms", "submit_ms", "samples", "unknown_leaves",
                     "memory_samples", "gallium_samples", "stack_pss_mib"))
    leaves = defaultdict(Counter)
    for phase, samples in read(sample_path):
        if not phase["profiled"]:
            raise ValueError("expected profiled runs")
        control = controls.pop(key(phase))
        if (phase["count"], phase["capture"]) != (control["count"], control["capture"]):
            raise ValueError("unmatched workload")
        threads = phase["threads"]
        pipe = sum(v for k, v in threads.items() if k.startswith("p1:llvmpipe"))
        counters = [*phase["cpu_ms"], *([0] if len(phase["cpu_ms"]) == 2 else []),
                    threads["p1:main"], pipe, threads.get("foot", 0)]
        unknown = copies = gallium = 0
        for frames in samples:
            leaf = frames[0] if frames else "[unknown]"
            leaves[phase["mode"]][leaf] += 1
            unknown += int("[unknown]" in leaf)
            copies += any(any(word in f for word in ("memcpy", "memmove", "malloc", "alloc::", "realloc"))
                          for f in frames)
            gallium += any("libgallium" in f for f in frames)
        output.writerow([*key(phase), phase["count"], sum(control["cpu_ms"]),
                         sum(phase["cpu_ms"]), *[round(v, 2) for v in counters],
                         *([round(v, 4) for v in phase["wall"]] or [""] * 7),
                         len(samples), unknown, copies, gallium, round(phase["pss"], 2)])
    if controls:
        raise ValueError(f"missing profiled workloads {list(controls)}")
    for mode, counts in leaves.items():
        print(mode, counts.most_common(8), file=sys.stderr)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sample_path")
    parser.add_argument("control_path")
    args = parser.parse_args()
    main(args.sample_path, args.control_path)
