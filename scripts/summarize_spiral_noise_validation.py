#!/usr/bin/env python3
"""Summarize serial current-preset response-noise measurements."""
import argparse
import csv
from collections import defaultdict
from pathlib import Path

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("directory", type=Path)
parser.add_argument("--output", type=Path, required=True)
parser.add_argument("--expected-groups", type=int, default=14)
parser.add_argument("--expected-trials", type=int, default=100)
parser.add_argument("--trial-offset", type=int, default=0)
args = parser.parse_args()
rows = []
for path in sorted(args.directory.glob("*.csv")):
    with path.open() as source:
        batch = list(csv.DictReader(source))
    assert len(batch) in (20, 25), f"Incomplete batch {path}"
    rows.extend(batch)
keys = {(r["height"], r["role"], r["workload"], r["trial"]) for r in rows}
assert len(keys) == len(rows), "Duplicate trials"
assert len(rows) == args.expected_trials * args.expected_groups, f"Expected {args.expected_trials * args.expected_groups} trials, found {len(rows)}"
groups = defaultdict(list)
for row in rows:
    groups[int(row["height"]), row["role"], row["workload"]].append(row)
summary = []
for (height, role, workload), trials in sorted(groups.items()):
    assert len(trials) == args.expected_trials
    assert {int(t["trial"]) for t in trials} == set(range(args.trial_offset, args.trial_offset + args.expected_trials))
    for field in ("nu1", "nu2", "setup_nu1", "setup_nu2", "t_exp_left",
                  "t_exp_right", "t_gsw", "t_conv", "q2_bits", "envelope_q1",
                  "envelope_tail_log2", "failure_estimate_log2", "model"):
        assert len({t[field] for t in trials}) == 1, f"Mixed {field} in group"
    first = trials[0]
    summary.append(dict(
        height=height,
        role="tree+kpir" if height in (20, 26, 28) else role,
        workload=workload,
        trials=len(trials),
        max_noise_q1=max(float(t["max_noise_q1"]) for t in trials),
        envelope_q1=first["envelope_q1"],
        envelope_exceedances=sum(t["inside_envelope"] == "false" for t in trials),
        decoding_failures=sum(t["decode_ok"] == "false" for t in trials),
        envelope_tail_log2=first["envelope_tail_log2"],
        failure_estimate_log2=first["failure_estimate_log2"],
        model=first["model"],
    ))
args.output.parent.mkdir(parents=True, exist_ok=True)
with args.output.open("w", newline="") as destination:
    writer = csv.DictWriter(destination, fieldnames=list(summary[0]))
    writer.writeheader()
    writer.writerows(summary)
raw_path = args.output.with_name(args.output.stem + "-trials.csv")
with raw_path.open("w", newline="") as destination:
    writer = csv.DictWriter(destination, fieldnames=list(rows[0]))
    writer.writeheader()
    writer.writerows(sorted(rows, key=lambda r: (int(r["height"]), r["role"], r["workload"], int(r["trial"]))))
for row in summary:
    print(row["height"], row["role"], row["workload"],
          f'{row["max_noise_q1"]:.4f} / {float(row["envelope_q1"]):.4f}',
          row["envelope_exceedances"], row["decoding_failures"])
print(f"Saved {len(rows)} trials and {len(summary)} summaries")
