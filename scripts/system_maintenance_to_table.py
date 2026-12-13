#!/usr/bin/env python3
"""Render the maintenance table from c8i-96x means; omit height-28 rescaling."""
import argparse
import csv
from pathlib import Path
import subprocess
import tempfile

from full_protocol_to_latex import HEIGHTS, REPO_ROOT, criterion_mean, format_ms


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--criterion-dir", type=Path,
                        default=REPO_ROOT / "c8i-96x/criterion")
    args = parser.parse_args()
    plots = REPO_ROOT / "scripts/plots"
    records = []
    for height in HEIGHTS:
        row = {"height": height}
        for operation, unit in [("insertion", 1e6), ("removal", 1e6), ("rescaling", 1e9)]:
            field = operation + ("_s" if operation == "rescaling" else "_ms")
            if operation == "rescaling" and height == 28:
                row[field] = None
                continue
            source = args.criterion_dir / f"database {operation} height {height}/new/estimates.json"
            value = criterion_mean(source)
            if value is None:
                raise FileNotFoundError(source)
            row[field] = value / unit
        records.append(row)
    with (plots / "data/system-maintenance.csv").open("w", newline="") as output:
        writer = csv.DictWriter(output, fieldnames=list(records[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(records)
    lines = [r"\begin{tabular}{l | c c c c c}",
             r"  $h$ & 20 & 22 & 24 & 26 & 28 \\", r"  \hline"]
    for label, field in [("Credential Insertion (ms)", "insertion_ms"),
                         ("Credential Removal (ms)", "removal_ms"),
                         ("Rescaling (s)", "rescaling_s")]:
        if field == "rescaling_s":
            lines.append(r"  \hline")
        lines.append("  " + label + " & " + " & ".join(format_ms(row[field]) for row in records) + r" \\")
    lines.append(r"\end{tabular}")
    table = plots / "table-system-maintenance.tex"
    table.write_text("\n".join(lines) + "\n")
    document = r"""\documentclass{article}
\begin{document}
\newsavebox{\maintenancetable}
\sbox{\maintenancetable}{
""" + table.read_text() + r"""
}
\pdfpagewidth=\dimexpr\wd\maintenancetable+4pt\relax
\pdfpageheight=\dimexpr\ht\maintenancetable+\dp\maintenancetable+4pt\relax
\pdfhorigin=0pt
\pdfvorigin=0pt
\shipout\vbox{\kern2pt\hbox{\kern2pt\usebox{\maintenancetable}}\kern2pt}
\end{document}
"""
    with tempfile.TemporaryDirectory(prefix="maintenance-table-") as build:
        source = Path(build) / "table.tex"
        source.write_text(document)
        result = subprocess.run(["pdflatex", "-interaction=nonstopmode", "-halt-on-error",
                                 f"-output-directory={build}", str(source)],
                                capture_output=True, text=True)
        if result.returncode:
            raise RuntimeError(result.stdout + result.stderr)
        table.with_suffix(".pdf").write_bytes(source.with_suffix(".pdf").read_bytes())
    subprocess.run(["pdftoppm", "-png", "-singlefile", "-r", "300",
                    str(table.with_suffix(".pdf")), str(table.with_suffix(""))], check=True)
    print(table.read_text())


if __name__ == "__main__":
    main()
