#!/usr/bin/env python3
"""Regenerate the current network-cost table with a 154 KB Vega proof.

Run with venv/bin/python scripts/network_costs_to_table.py.
PIR message sizes come from the serial Rust network-cost check. MB and KB
use decimal units. The exact byte totals are saved alongside the table.
"""
import argparse
import csv
import importlib.util
from pathlib import Path
import subprocess
import tempfile

from full_protocol_to_latex import (
    HEIGHTS, REPO_ROOT, format_ms, replace_table_row, server_network_costs,
    render_network_graph, render_large_font_variant,
)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--proof-kb", type=int, default=154,
                        help="Vega proof size in decimal KB (default: 154)")
    args = parser.parse_args()
    assert args.proof_kb > 0
    costs = server_network_costs()
    plots = REPO_ROOT / "scripts/plots"
    records = []
    for height in HEIGHTS:
        row = dict(height=height, **costs[height], zk_proof=args.proof_kb * 1000)
        row["total"] = sum(value for key, value in row.items() if key != "height")
        records.append(row)
    data_path = plots / "data/system-network-bytes.csv"
    with data_path.open("w", newline="") as destination:
        writer = csv.DictWriter(destination, fieldnames=list(records[0]))
        writer.writeheader()
        writer.writerows(records)

    rows = [
        ("Public Params (MB)", "public_params", 1_000_000),
        ("TreePIR Query (KB)", "treepir_query", 1000),
        ("TreePIR Response (KB)", "treepir_response", 1000),
        ("KPIR Query (KB)", "kpir_query", 1000),
        ("KPIR Response (KB)", "kpir_response", 1000),
        ("ZK Proof (KB)", "zk_proof", 1000),
    ]
    lines = [r"$h$ & " + " & ".join(map(str, HEIGHTS)) + r" \\", r"\hline"]
    for label, field, unit in rows:
        values = [str(args.proof_kb) if field == "zk_proof" else format_ms(row[field] / unit)
                  for row in records]
        lines.append(label + " & " + " & ".join(values) + r" \\")
    lines += [r"\hline\hline", "Total (MB) & "
              + " & ".join(format_ms(row["total"] / 1_000_000) for row in records) + r" \\"]
    tabular = "\\begin{tabular}{l|ccccc}\n" + "\n".join(lines) + "\n\\end{tabular}"
    # Ship the saved table directly, giving the PDF its natural dimensions.
    document = r"""\documentclass{article}
\begin{document}
\newsavebox{\networktable}
\sbox{\networktable}{
""" + tabular + r"""
}
\pdfpagewidth=\dimexpr\wd\networktable+4pt\relax
\pdfpageheight=\dimexpr\ht\networktable+\dp\networktable+4pt\relax
\pdfhorigin=0pt
\pdfvorigin=0pt
\shipout\vbox{\kern2pt\hbox{\kern2pt\usebox{\networktable}}\kern2pt}
\end{document}
"""
    table = plots / "table-system-network.tex"
    table.write_text(document)
    with tempfile.TemporaryDirectory(prefix="network-table-") as build:
        result = subprocess.run(
            ["pdflatex", "-interaction=nonstopmode", "-halt-on-error",
             f"-output-directory={build}", str(table)],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
        )
        if result.returncode:
            raise RuntimeError(result.stdout)
        table.with_suffix(".pdf").write_bytes((Path(build) / table.with_suffix(".pdf").name).read_bytes())
    subprocess.run(["pdftoppm", "-png", "-singlefile", "-r", "220",
                    str(table.with_suffix(".pdf")), str(table.with_suffix(""))], check=True)

    # Refresh the paper's existing MB table and the figures derived from it.
    paper_table = REPO_ROOT / "scripts/network.tex"
    paper = paper_table.read_text()
    for label, field, _ in rows:
        paper_label = "Spiral Public Params (MB)" if field == "public_params" else label.replace("(KB)", "(MB)")
        values = ([format(args.proof_kb / 1000, "g")] * len(HEIGHTS)
                  if field == "zk_proof" else [format_ms(row[field] / 1_000_000) for row in records])
        paper = replace_table_row(paper, paper_label, values)
    paper = replace_table_row(paper, "Total Communication (MB)",
                              [format_ms(row["total"] / 1_000_000) for row in records])
    paper_table.write_text(paper)
    graph = render_network_graph(paper)
    (REPO_ROOT / "scripts/network.svg").write_text(graph + "\n")
    (REPO_ROOT / "scripts/network_2x_font.svg").write_text(render_large_font_variant(graph) + "\n")
    spec = importlib.util.spec_from_file_location("plot_data", plots / "gen_plot_data.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    module.build_network(REPO_ROOT / "scripts", plots / "data")
    caption = plots / "figure-system-network.tex"
    text = caption.read_text()
    text = text.replace("together stay below \\SI{1.5}{\\mega\\byte}",
                        "together total at most about \\SI{1.6}{\\mega\\byte}")
    caption.write_text(text)
    for row in records:
        print(row)
    print(f"Updated {table.with_suffix('.png')}")


if __name__ == "__main__":
    main()
