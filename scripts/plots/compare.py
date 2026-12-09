#!/usr/bin/env python3
"""Every figure of the evaluation twice, side by side: from the data the paper's figures were made
from (scripts/plots/data-paper/) and from the data in scripts/plots/data/ (yours, after `make data`).

    python3 scripts/plots/compare.py            # or: make compare (runs make data first)

Writes scripts/plots/build/compare.pdf: one row per figure, the paper's on the left, yours on the
right, marked "same data" when none of the files the figure reads differ. data-paper/ is a copy of
the plot data as it went into the paper (scripts/export_to_paper.sh refreshes it).
"""
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

PLOTS = Path(__file__).resolve().parent
SCRIPTS = PLOTS.parent
OUT = PLOTS / "build" / "compare.pdf"
VARIANTS = {"paper": PLOTS / "data-paper", "yours": PLOTS / "data"}


def figures():
    """The figures and tables of figures.tex, in its order, and the preamble before \\begin{document}."""
    text = (PLOTS / "figures.tex").read_text()
    preamble = text[: text.index("\\begin{document}")]
    body = text[text.index("\\begin{document}"):]
    return preamble, re.findall(r"\\input\{plots/((?:figure|table)-[a-z0-9-]+)\}", body)


def data_files(name):
    """The plot data files a figure reads."""
    src = (PLOTS / f"{name}.tex").read_text()
    files = set(re.findall(r"plots/data/([A-Za-z0-9_.-]+)", src))
    return sorted(f if "." in f else f + ".tex" for f in files)


def lines(path):
    """A data file's lines, whatever their line endings; None if it is missing."""
    return path.read_text().splitlines() if path.is_file() else None


def build(variant, data_dir, preamble, names, work):
    """Compiles each figure on its own against `data_dir`; returns {name: cropped pdf or None}."""
    root = work / variant
    (root / "plots").mkdir(parents=True)
    for f in PLOTS.glob("*.tex"):
        (root / "plots" / f.name).symlink_to(f)
    (root / "plots" / "data").symlink_to(data_dir)
    built = {}
    for n, name in enumerate(names):
        tex = root / f"{name}.tex"
        tex.write_text(f"{preamble}\\pagestyle{{empty}}\n\\begin{{document}}\n"
                       f"\\setcounter{{figure}}{{{n}}}\\setcounter{{table}}{{{n}}}\n"
                       f"\\input{{plots/{name}}}\n\\end{{document}}\n")
        ok = subprocess.run(["pdflatex", "-interaction=nonstopmode", "-halt-on-error", tex.name],
                            cwd=root, capture_output=True).returncode == 0
        if not ok:
            print(f"  {variant}: {name} did not build (see {root / (name + '.log')})", file=sys.stderr)
            built[name] = None
            continue
        crop = root / f"{name}-crop.pdf"
        subprocess.run(["pdfcrop", "--margins", "6", f"{name}.pdf", crop.name], cwd=root, capture_output=True, check=True)
        built[name] = crop
    return built


def main():
    for tool in ("pdflatex", "pdfcrop"):
        if not shutil.which(tool):
            sys.exit(f"{tool} not found: install TeX Live (or use the Docker image, make docker)")
    missing = [v for v, d in VARIANTS.items() if not d.is_dir()]
    if missing:
        sys.exit(f"no {', '.join(str(VARIANTS[v]) for v in missing)}")
    preamble, names = figures()
    with tempfile.TemporaryDirectory(prefix="pirsona-compare-") as tmp:
        work = Path(tmp)
        built = {v: build(v, d, preamble, names, work) for v, d in VARIANTS.items()}
        rows = []
        for name in names:
            same = all(lines(VARIANTS["paper"] / f) == lines(VARIANTS["yours"] / f) for f in data_files(name))
            cell = lambda v: (f"\\includegraphics[width=\\linewidth,height=0.38\\textheight,keepaspectratio]{{{built[v][name]}}}"
                              if built[v][name] else "\\textit{did not build}")
            rows.append(
                f"\\noindent\\textbf{{\\detokenize{{{name}}}}} \\hfill {'same data' if same else 'data differs'}\\par\\smallskip\n"
                f"\\noindent\\begin{{minipage}}[t]{{0.485\\linewidth}}\\centering\\small Paper (\\texttt{{data-paper/}})\\par\\smallskip {cell('paper')}\\end{{minipage}}\\hfill\n"
                f"\\begin{{minipage}}[t]{{0.485\\linewidth}}\\centering\\small Yours (\\texttt{{data/}})\\par\\smallskip {cell('yours')}\\end{{minipage}}\n"
                "\\par\\bigskip\\hrule\\bigskip\n")
        doc = work / "compare.tex"
        doc.write_text(
            "\\documentclass[10pt]{article}\n\\usepackage[letterpaper,landscape,margin=0.5in]{geometry}\n"
            "\\usepackage{graphicx}\n\\pagestyle{empty}\n\\begin{document}\n"
            "\\section*{Figures: the paper's data next to yours}\n"
            "Left: \\texttt{scripts/plots/data-paper/}, the data behind the paper's figures. "
            "Right: \\texttt{scripts/plots/data/}, regenerated from the results in this checkout (\\texttt{make data}).\n\\bigskip\n\n"
            + "".join(rows) + "\\end{document}\n")
        if subprocess.run(["pdflatex", "-interaction=nonstopmode", "-halt-on-error", doc.name],
                          cwd=work, capture_output=True).returncode != 0:
            sys.exit(f"compare.tex did not build:\n{(work / 'compare.log').read_text()[-2000:]}")
        OUT.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(work / "compare.pdf", OUT)
    print(OUT.relative_to(SCRIPTS.parent))


if __name__ == "__main__":
    main()
