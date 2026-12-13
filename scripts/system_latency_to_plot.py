#!/usr/bin/env python3
"""Update system latency from c8i-96x Criterion means and the supplied ZK table.

Run: venv/bin/python scripts/system_latency_to_plot.py
The ZK CSV transcribes the Apple M5 Pro proof times and server verification
times from the user-provided Vega table. All source times are milliseconds;
the plot CSV uses seconds. Signature proving overlaps TreePIR retrieval.
"""
import argparse
import csv
import json
from pathlib import Path

import plotstyle as ps
from matplotlib.patches import Patch
from matplotlib.lines import Line2D
import matplotlib.pyplot as plt

ROOT = Path(__file__).resolve().parent.parent
PLOTS = ROOT / "scripts/plots"
HEIGHTS = (20, 22, 24, 26, 28)
STAGES = {
    "pubparams": "pub_param_generation",
    "kpir_query": "kpir_query_generation",
    "kpir_eval": "kpir_server_evaluation",
    "kpir_extract": "kpir_response_processing",
    "treepir_query": "treepir_query_generation",
    "treepir_eval": "treepir_server_evaluation",
    "treepir_extract": "treepir_response_processing",
}
COLORS = ["#737373", "#2171B5", "#238B45", "#CB181D", "#FB6A4A", "yellow"]
LABELS = ["Public parameters", "Keyword PIR", "Merkle-path PIR",
          "Signature proof", "Accumulator proof", "Verification"]


def render(records):
    """PNG/PDF preview of the paper's existing split-bar, broken-axis figure."""
    ps.use_style()
    plt.rcParams.update({"grid.color": "#e0e0e0", "grid.alpha": 1})
    fig, (top, ax) = plt.subplots(2, 1, figsize=(5.0, 4.5), sharex=True,
                                 gridspec_kw={"height_ratios": [1, 3.5], "hspace": .13})
    for index, row in enumerate(records):
        setup = row["pubparams"]
        kpir = setup + row["kpir"]
        tree = kpir + row["treepir"]
        sig = kpir + row["sig_proof"]
        parallel = max(tree, sig)
        acc = parallel + row["acc_proof"]
        segments = [(index, 0, setup, .6), (index, setup, kpir, .6),
                    (index-.15, kpir, tree, .3), (index+.15, kpir, sig, .3),
                    (index, parallel, acc, .6), (index, acc, row["total"], .6)]
        for (x, bottom, end, width), color in zip(segments, COLORS):
            ax.bar(x, end-bottom, width, bottom=bottom,
                   color=color, edgecolor="white", linewidth=.2)
        ax.annotate(f"{row['total']:.1f}", (index, row["total"]),
                    xytext=(0, 3), textcoords="offset points", ha="center", fontsize=8)
    ax.set(xlim=(-.65, 4.65), ylim=(0, 4.5), yticks=range(5),
           xticks=range(5), xticklabels=[f"$2^{{{h}}}$" for h in HEIGHTS],
           xlabel="Enrolled credentials")
    ax.set_yticks([.5, 1.5, 2.5, 3.5, 4.5], minor=True)
    ax.tick_params(axis="y", which="minor", length=3, labelleft=False)
    ax.grid(True, axis="y", which="minor", color="#f0f0f0",
            linewidth=.48, alpha=1)
    top.set(ylim=(24.5, 26.1), yticks=[24.5])
    top.tick_params(axis="x", which="both", bottom=False, labelbottom=False)
    top.spines["bottom"].set_visible(False)
    top.hlines(24.5, -.5, 4.5, colors="#444444", linestyles="--", linewidth=.7)
    top.text(-.42, 24.65, "Average CAPTCHA Solve Time: 24.5 s", fontsize=8)
    fig.legend([Patch(facecolor=c) for c in COLORS], LABELS, ncol=3,
               loc="upper center", bbox_to_anchor=(.55, 1), fontsize=8)
    fig.supylabel("Latency (s)", x=.02, fontsize=9)
    fig.subplots_adjust(left=.13, right=.99, top=.82, bottom=.13)
    # One shared break, matching the TikZ source's continuous left axis.
    x = ax.get_position().x0
    low, high = ax.get_position().y1, top.get_position().y0
    middle = (low + high) / 2
    def line(xs, ys, color, width):
        fig.add_artist(Line2D(xs, ys, transform=fig.transFigure,
                             color=color, linewidth=width))
    line([x, x], [low, high], "black", .8)
    line([x, x], [middle-.006, middle+.006], "white", 4)
    for offset in [-.006, .006]:
        line([x+offset-.008, x+offset+.008],
             [middle-.006, middle+.006], "black", .6)
    ps.save(fig, PLOTS / "figure-system-latency", formats=("pdf", "png"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--criterion-dir", type=Path, default=ROOT / "c8i-96x/criterion")
    parser.add_argument("--cores", type=int, default=384)
    parser.add_argument("--zk-times", type=Path,
                        default=PLOTS / "data/m5-vega-image-times.csv")
    args = parser.parse_args()
    with args.zk_times.open() as source:
        zk = {int(row["height"]): row for row in csv.DictReader(source)}
    records = []
    for height in HEIGHTS:
        row = dict(h=height, label=f"$2^{{{height}}}$", credentials=2**height,
                   prover="m5-vega-image")
        for field, benchmark in STAGES.items():
            path = (args.criterion_dir / f"full_protocol_h_{height}_c_{args.cores}"
                    / benchmark / "new/estimates.json")
            row[field] = json.loads(path.read_text())["mean"]["point_estimate"] / 1e9
        for field in ("sig_proof", "acc_proof", "verify"):
            row[field] = float(zk[height][field + "_ms"]) / 1000
        for phase in ("kpir", "treepir"):
            row[phase] = sum(row[phase + "_" + step] for step in ("query", "eval", "extract"))
        row["total"] = (row["pubparams"] + row["kpir"]
                        + max(row["treepir"], row["sig_proof"])
                        + row["acc_proof"] + row["verify"])
        records.append(row)
    destination = PLOTS / "data/system-latency.csv"
    with destination.open("w", newline="") as output:
        writer = csv.DictWriter(output, fieldnames=list(records[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(records)
    render(records)
    for row in records:
        print(f"h={row['h']}: {row['total']:.6f} seconds")


if __name__ == "__main__":
    main()
