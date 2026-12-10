#!/usr/bin/env python3
"""Database maintenance costs (insertion, removal, rescaling) from Criterion output to CSV.

Reads the `database` benchmark's estimates and writes scripts/plots/data/database-maintenance.csv,
one row per tree height: insertion and removal in milliseconds, rescaling in seconds. A cell with
no measurement is left empty.

By default it reads this checkout's own run (`cargo bench --bench database`, part of make server)
in target/criterion/, and writes nothing if there is none. The paper's runs are stored in
results/paper/server/: insertion from the m8i.24xlarge run (the one the Zcash comparison uses, so
both systems were measured on one machine), removal from the c8i.96xlarge run of 2026-12-10 and
rescaling from the earlier one (make paper-data does this):

    python3 scripts/database_to_csv.py \
      --insertion-dir results/paper/server/m8i-24x-zcash/pirsona-criterion \
      --maintenance-dir results/paper/server/c8i-96x-2026-12-10/criterion \
      --rescaling-dir results/paper/server/c8i-96x-database/criterion --out /tmp/database.csv
"""

from __future__ import annotations

import argparse
import csv
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CRITERION = ROOT / "target" / "criterion"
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
    p.add_argument("--criterion-dir", type=Path, default=CRITERION, help="one Criterion directory for all three operations (default: %(default)s)")
    p.add_argument("--insertion-dir", type=Path, default=None, help="Criterion directory of the insertion runs (default: --criterion-dir)")
    p.add_argument("--maintenance-dir", type=Path, default=None, help="Criterion directory of removal and rescaling (default: --criterion-dir)")
    p.add_argument("--rescaling-dir", type=Path, default=None, help="Criterion directory of the rescaling runs (default: --maintenance-dir)")
    p.add_argument("--out", type=Path, default=ROOT / "scripts" / "plots" / "data" / "database-maintenance.csv")
    a = p.parse_args()
    insertion = a.insertion_dir or a.criterion_dir
    maintenance = a.maintenance_dir or a.criterion_dir
    rescaling = a.rescaling_dir or maintenance

    rows = []
    for h in HEIGHTS:
        row = [h, 2**h, cell(mean_ns(insertion, "insertion", h), 1e6), cell(mean_ns(maintenance, "removal", h), 1e6),
               cell(mean_ns(rescaling, "rescaling", h), 1e9)]
        if any(row[2:]):
            rows.append(row)
    if not rows:
        print(f"skipping {a.out.name}: no database benchmark in {insertion} (make server runs it)")
        return
    a.out.parent.mkdir(parents=True, exist_ok=True)
    with a.out.open("w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["h", "credentials", "insertion_ms", "removal_ms", "rescaling_s"])
        w.writerows(rows)
    print(f"wrote {a.out.relative_to(ROOT) if a.out.is_relative_to(ROOT) else a.out} ({len(rows)} rows)")


if __name__ == "__main__":
    main()
