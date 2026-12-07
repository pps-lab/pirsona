#!/usr/bin/env python3
"""Database maintenance costs (insertion, removal, rescaling) from Criterion output to CSV.

Reads the `database` benchmark's estimates and writes scripts/plots/data/database-maintenance.csv,
one row per tree height: insertion and removal in milliseconds, rescaling in seconds. A cell with
no measurement is left empty.

By default it reads the runs stored in results/server/: insertion from the m8i.24xlarge run (the
one the Zcash comparison uses, so both systems were measured on one machine), removal and rescaling
from the c8i.96xlarge run. After a fresh `cargo bench --bench database`, pass

    python3 scripts/database_to_csv.py --criterion-dir target/criterion

to read all three from there.
"""

from __future__ import annotations

import argparse
import csv
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SERVER = ROOT / "results" / "server"
HEIGHTS = (19, 20, 22, 24, 26, 28)


def mean_ns(criterion: Path, operation: str, height: int):
    path = criterion / f"database {operation} height {height}" / "new" / "estimates.json"
    if not path.is_file():
        return None
    return json.loads(path.read_text())["mean"]["point_estimate"]


def cell(value, divisor: float) -> str:
    return "" if value is None else f"{value / divisor:.6g}"


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--criterion-dir", type=Path, default=None, help="one Criterion directory for all three operations")
    p.add_argument("--insertion-dir", type=Path, default=SERVER / "m8i-24x-zcash" / "pirsona-criterion")
    p.add_argument("--maintenance-dir", type=Path, default=SERVER / "c8i-96x-database" / "criterion")
    p.add_argument("--out", type=Path, default=ROOT / "scripts" / "plots" / "data" / "database-maintenance.csv")
    a = p.parse_args()
    insertion = a.criterion_dir or a.insertion_dir
    maintenance = a.criterion_dir or a.maintenance_dir

    rows = []
    for h in HEIGHTS:
        row = [h, 2**h, cell(mean_ns(insertion, "insertion", h), 1e6), cell(mean_ns(maintenance, "removal", h), 1e6),
               cell(mean_ns(maintenance, "rescaling", h), 1e9)]
        if any(row[2:]):
            rows.append(row)
    a.out.parent.mkdir(parents=True, exist_ok=True)
    with a.out.open("w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["h", "credentials", "insertion_ms", "removal_ms", "rescaling_s"])
        w.writerows(rows)
    print(f"wrote {a.out.relative_to(ROOT) if a.out.is_relative_to(ROOT) else a.out} ({len(rows)} rows)")


if __name__ == "__main__":
    main()
