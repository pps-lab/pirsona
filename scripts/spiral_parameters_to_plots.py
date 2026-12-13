#!/usr/bin/env python3
"""Refresh the Spiral setup comparison using serialized protocol setups.

Run with venv/bin/python scripts/spiral_parameters_to_plots.py. Query shape
signatures guard against reusing stale latencies. Bound-model revisions update
the failure columns independently of latency. The one-time --migrate-legacy
option imports a historical CSV whose unchanged query shapes were checked.
"""
import argparse
import csv
from decimal import Decimal
import io
import os
from pathlib import Path
import subprocess
import tempfile

os.environ.setdefault("MPLCONFIGDIR", str(Path(tempfile.gettempdir()) / "spiral-matplotlib"))
import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.patches import Patch
import numpy as np

ROOT = Path(__file__).resolve().parents[1]
PLOTS = ROOT / "scripts/plots"
HEIGHTS = [20, 22, 24, 26, 28]


def two_digits(value):
    """Two significant digits, written without scientific notation."""
    rounded = Decimal(format(float(value), ".2g"))
    if not rounded:
        return "0.0"
    return format(rounded.quantize(Decimal(1).scaleb(rounded.adjusted() - 1)), "f")


def write_csv(path, fields, rows):
    with path.open("w", newline="") as out:
        writer = csv.DictWriter(out, fieldnames=fields)
        writer.writeheader()
        writer.writerows(rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--migrate-legacy", action="store_true",
                        help="record verified query signatures for historical latency CSVs")
    args = parser.parse_args()
    result = subprocess.run(
        ["cargo", "run", "--offline", "--release", "--quiet", "--example", "spiral_plot_data"],
        cwd=ROOT, text=True, stdout=subprocess.PIPE, check=True,
    )
    metadata = {
        (int(row["height"]), row["preset"]): row
        for row in csv.DictReader(io.StringIO(result.stdout))
    }
    write_csv(ROOT / "benchmarks/spiral-parameter-bounds.csv",
              list(next(iter(metadata.values()))), metadata.values())
    latency_path = ROOT / "benchmarks/spiral-network-latency.csv"
    with latency_path.open() as source:
        reader = csv.DictReader(source)
        fields, latency = reader.fieldnames, list(reader)
    fields += [key for key in ["failure_bound_model", "old_query_signature", "new_query_signature",
                              "old_heuristic_log2_failure", "new_heuristic_log2_failure"]
               if key not in fields]
    for row in latency:
        height = int(row["credentials_log2"] or 0)
        for preset in ["Old", "New"]:
            current = metadata[height, preset]
            prefix = preset.lower()
            signature_key = prefix + "_query_signature"
            previous = row.get(signature_key)
            if not previous:
                assert args.migrate_legacy, "Verify legacy query shapes and use --migrate-legacy once"
                row[signature_key] = current["query_signature"]
            else:
                assert previous == current["query_signature"], (
                    f"Rebenchmark changed {preset} query parameters at height {height}")
            if not row.get("failure_bound_model"):
                row[prefix + "_heuristic_log2_failure"] = row[prefix + "_log2_failure"]
            row[prefix + "_log2_failure"] = current["log2_failure"]
            row[prefix + "_public_bytes"] = current["public_bytes"]
        row["failure_bound_model"] = metadata[height, "New"]["bound_model"]
    write_csv(latency_path, fields, latency)

    breakdown = []
    for height in HEIGHTS:
        for preset in ["Old", "New"]:
            current = metadata[height, preset]
            breakdown.append(dict(
                credentials_log2=height, preset=preset,
                **{key: int(current[key]) for key in ["left_bytes", "right_bytes", "other_bytes"]},
            ))
    write_csv(ROOT / "benchmarks/spiral-public-parameter-breakdown.csv",
              list(breakdown[0]), breakdown)

    # Preserve the existing centered columns, double rules and caption-free table.
    table_rows = {}
    for row in latency:
        if row["credentials_log2"] not in {str(h) for h in HEIGHTS}:
            continue
        height = int(row["credentials_log2"])
        cells = [f"$2^{{{height}}}$", two_digits(row["size_mb"])]
        for prefix in ["old", "new"]:
            failure = float(row[prefix + "_log2_failure"])
            failure_cell = (r"$\le 2^{0}$" if failure == 0 else "$0$" if failure == float("-inf")
                            else "$2^{-" + two_digits(-failure) + "}$")
            cells += [two_digits(float(row[prefix + "_public_bytes"]) / 1e6),
                      failure_cell,
                      two_digits(row[prefix + "_mean_ms"])]
        table_rows[f"$2^{{{height}}}$"] = " & ".join(cells) + r" \\"
    table = PLOTS / "table-spiral-network.tex"
    lines = table.read_text().splitlines()
    replaced = set()
    for i, line in enumerate(lines):
        if line.startswith("Credentials &"):
            cells = line.split(" & ")
            cells[3], cells[6] = "Old Estimated", "New Estimated"
            lines[i] = " & ".join(cells)
        if line.startswith(" & Size"):
            cells = line.split(" & ")
            cells[3] = cells[6] = "Failure Rate"
            lines[i] = " & ".join(cells)
        key = line.split(" & ", 1)[0]
        if key in table_rows:
            lines[i] = table_rows[key]
            replaced.add(key)
    assert replaced == set(table_rows)
    table.write_text("\n".join(lines) + "\n")

    # Four '/' hatches give a perpendicular spacing of 144/(24*sqrt(2))
    # points. Half that stroke width gives equal blue and red stripe widths.
    plt.rcParams["hatch.linewidth"] = 72 / (24 * 2 ** .5)
    fig, ax = plt.subplots(figsize=(10, 5.5), layout="constrained")
    x, width = np.arange(len(HEIGHTS)), .34
    colors = ["#8a9a85", "#396e9e", "#e4934a"]
    for k, preset in enumerate(["Old", "New"]):
        bottom = np.zeros(len(HEIGHTS))
        for j, (field, label) in enumerate([
            ("other_bytes", "Other public parameters"),
            ("left_bytes", "Left expansion keys"),
            ("right_bytes", "Right expansion keys"),
        ]):
            values = np.array([int(metadata[h, preset][field]) for h in HEIGHTS]) / 1e6
            style = (dict(color=colors[1], edgecolor="#c44747", hatch="////", linewidth=0)
                     if preset == "New" and field == "left_bytes" else
                     dict(color=colors[j], edgecolor="white", linewidth=.5))
            ax.bar(x + (k - .5) * width, values, width, bottom=bottom,
                   label=label if preset == "Old" else None, **style)
            bottom += values
        for xx, top in zip(x + (k - .5) * width, bottom):
            ax.text(xx, top + .10, two_digits(top), ha="center", va="bottom", fontsize=9)
            ax.text(xx, -.25, preset, ha="center", va="top", fontsize=9)
    ax.set_xticks(x, [metadata[h, "New"]["size_mb"] for h in HEIGHTS])
    ax.tick_params(axis="x", pad=25, length=0)
    ax.set_xlabel("Spiral database size (MB)")
    ax.set_ylabel("Public parameter size (MB)")
    ax.set_ylim(0, max(int(row["public_bytes"]) / 1e6 for row in metadata.values()) * 1.15)
    ax.yaxis.grid(True, alpha=.25)
    ax.set_axisbelow(True)
    ax.spines[["top", "right"]].set_visible(False)
    handles, labels = ax.get_legend_handles_labels()
    handles.append(Patch(facecolor=colors[1], edgecolor="#c44747", hatch="////"))
    ax.legend(handles, labels + ["Shared expansion keys"],
              loc="upper left", ncol=2, frameon=False)
    for extension in ["png", "pdf"]:
        fig.savefig(PLOTS / f"figure-spiral-public-parameters.{extension}", dpi=220)
    plt.close(fig)

    with tempfile.TemporaryDirectory(prefix="spiral-table-") as build:
        subprocess.run(["pdflatex", "-interaction=nonstopmode", "-halt-on-error",
                        f"-output-directory={build}", str(table)],
                       stdout=subprocess.PIPE, stderr=subprocess.STDOUT, check=True)
        # Crop the existing large standalone page to its table, as in the PNG.
        import shutil
        shutil.copy2(Path(build) / "table-spiral-network.pdf", table.with_suffix(".pdf"))
        subprocess.run(["pdftoppm", "-png", "-singlefile", "-r", "220",
                        str(table.with_suffix(".pdf")), str(Path(build) / "table")], check=True)
        from PIL import Image, ImageChops
        with Image.open(Path(build) / "table.png") as page:
            bounds = ImageChops.difference(page, Image.new(page.mode, page.size, "white")).getbbox()
            assert bounds
            page.crop((max(0, bounds[0] - 20), max(0, bounds[1] - 20),
                       min(page.width, bounds[2] + 20), min(page.height, bounds[3] + 20))) \
                .save(table.with_suffix(".png"))
    print("Updated figure-spiral-public-parameters and table-spiral-network (PNG/PDF/LaTeX).")


if __name__ == "__main__":
    main()
