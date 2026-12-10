#!/usr/bin/env python3
"""Every figure of the evaluation twice, side by side: from the data the paper's figures were made
from (scripts/plots/data-paper/) and from the data in scripts/plots/data/ (yours, after `make data`).

    python3 scripts/plots/compare.py            # or: make compare (runs make data first)

Writes scripts/plots/build/compare.pdf, and the same as a static page that opens without a server,
scripts/plots/build/compare.html (the figures embedded as SVG; needs pdftocairo from poppler): one row per figure, the paper's on the left, yours on the
right, marked "same data" when none of the files the figure reads differ. data-paper/ is a copy of
the plot data as it went into the paper (scripts/export_to_paper.sh refreshes it). data/ holds only
what your own runs produced, so a figure whose data you have not made yet is marked "not run".
data-paper/ holds only what the paper's figures were made from: a figure it has no data for (one
that is not in the paper, or whose runs were not recorded) is marked "no paper data" on the left.
After the figures comes every number the text reports (the macros of e2e-numbers.tex and
eval-numbers.tex, scripts/numbers_to_tex.py), the paper's value next to yours.
"""
import re
import shutil
import subprocess
import sys
import tempfile
import base64
import html
from pathlib import Path

PLOTS = Path(__file__).resolve().parent
SCRIPTS = PLOTS.parent
OUT = PLOTS / "build" / "compare.pdf"
HTML = PLOTS / "build" / "compare.html"
VARIANTS = {"paper": PLOTS / "data-paper", "yours": PLOTS / "data"}


def figures():
    """The figures and tables of figures.tex, in its order, and the preamble before \\begin{document}."""
    text = (PLOTS / "figures.tex").read_text()
    preamble = text[: text.index("\\begin{document}")]
    body = text[text.index("\\begin{document}"):]
    return preamble, re.findall(r"\\input\{plots/((?:figure|table)-[a-z0-9-]+)\}", body)


# What to run to collect a data file, for figures shown as "not run" (README.md, "Reproducing
# the results"); make compare then remakes the plot data and this file.
SERVER = "make server REMOTE=ubuntu@<address>"
PHONE = "make phone REMOTE=ubuntu@<address>"
TO_RUN = {
    "system-latency-link-phone.csv": PHONE,
    "e2e-constrained.csv": PHONE + " (2^28, direct and through the relay)",
    "system-latency-link-server.csv": f"{SERVER} and make laptop",
    "system-latency-link-laptop.csv": f"{SERVER} E2E=1 (not in the paper)",
    "system-latency-link.csv": f"{SERVER} and make laptop, or {PHONE}",
    "zk-table.tex": f"make laptop (the phone's rows: {PHONE})",
    "zk-table-noir.tex": f"make laptop (the phone's rows: {PHONE})",
    "zcash-insertion.csv": SERVER,
    "system-latency.csv": f"{SERVER} and make laptop",
    "latency-table.tex": f"{SERVER} and make laptop",
    "system-network.csv": f"{SERVER} and make laptop",
    "network-table.tex": f"{SERVER} and make laptop (the messages as sent: {PHONE})",
}


def to_run(missing):
    """What to run for these missing data files, each command once."""
    steps = []
    for f in missing:
        step = TO_RUN.get(f)
        if step and step not in steps:
            steps.append(step)
    return "; ".join(steps)


def data_files(name):
    """The plot data files a figure reads."""
    src = (PLOTS / f"{name}.tex").read_text()
    files = set(re.findall(r"plots/data/([A-Za-z0-9_.-]+)", src))
    return sorted({f if "." in f else f + ".tex" for f in files})


def lines(path):
    """A data file's lines, whatever their line endings; None if it is missing."""
    return path.read_text().splitlines() if path.is_file() else None


NUMBER_FILES = ("eval-numbers.tex", "e2e-numbers.tex")
MACRO = re.compile(r"\\newcommand\{\\(\w+)\}\{(.*)\}\s*%\s*(.*)$")


def numbers(data_dir):
    """The number macros of a data folder, in order: [(section title or None, name, value or None
    if missing, unit, what it is, source)]."""
    out = []
    for name in NUMBER_FILES:
        section = "End-to-end runs, per stage (e2e-numbers.tex)" if name.startswith("e2e") else None
        for line in lines(data_dir / name) or []:
            if line.startswith("% --- "):
                section = line[6:]
            m = MACRO.match(line)
            if m:
                note = [part.strip() for part in m.group(3).split(" | ")] + ["", ""]
                out.append((section, m.group(1), None if "evalmissing" in m.group(2) else m.group(2), note[0], note[1], note[2]))
                section = None
    return out


def tex(text):
    """Plain text made safe for LaTeX."""
    for a, b in (("\\", "\\textbackslash "), ("%", "\\%"), ("_", "\\_"), ("^", "\\^{}"), ("&", "\\&"), ("#", "\\#"), ("$", "\\$")):
        text = text.replace(a, b)
    return re.sub(r"2\\\^\{\}(\d+)", r"$2^{\1}$", text)


def number_rows():
    """The numbers of the text: [(section or None, what, macro, the paper's value, yours, differs)],
    and the status line."""
    paper, yours = numbers(VARIANTS["paper"]), numbers(VARIANTS["yours"])
    mine = {name: value for _, name, value, *_ in yours}
    known = {name for _, name, *_ in paper}
    rows, differ, run = [], 0, 0
    for section, name, value, unit, what, source in paper + [row for row in yours if row[1] not in known]:
        other = mine.get(name)
        run += other is not None
        changed = other is not None and name in known and other != value
        differ += changed
        rows.append((section, what + (f" ({unit})" if unit else ""), name, value if name in known else None, other, changed))
    status = "not run" if not run else (f"{differ} differ" if differ else "same numbers")
    return rows, status


def numbers_section():
    """The numbers of the text as a table: what, macro, the paper's value, yours."""
    paper, yours = numbers(VARIANTS["paper"]), numbers(VARIANTS["yours"])
    mine = {name: value for _, name, value, *_ in yours}
    known = {name for _, name, *_ in paper}
    rows, differ, run = [], 0, 0
    for section, name, value, unit, what, source in paper + [row for row in yours if row[1] not in known]:
        if section:
            rows.append("\\addlinespace\\multicolumn{5}{@{}l}{\\textbf{" + tex(section) + "}}\\\\\\addlinespace\n")
        other = mine.get(name)
        run += other is not None
        changed = other is not None and name in known and other != value
        differ += changed
        cell = lambda v: "--" if v is None else tex(v)
        label = tex(what) + (" (" + tex(unit) + ")" if unit else "")
        theirs = cell(value if name in known else None)
        ours = "\\textbf{" + cell(other) + "}" if changed else cell(other)
        mark = "$\\neq$" if changed else ""
        rows.append(label + " & \\texttt{\\textbackslash " + name + "} & " + theirs + " & " + ours + " & " + mark + " \\\\\n")
    if not rows:
        return ""
    status = "not run" if not run else (f"{differ} differ" if differ else "same numbers")
    return ("\\clearpage\n\\section*{Numbers in the text}\n"
            "Every number the text reports is a macro of \\texttt{eval-numbers.tex} or \\texttt{e2e-numbers.tex}, computed "
            "from the plot data in the same folder (\\texttt{scripts/numbers\\_to\\_tex.py}; the comment after each macro "
            "there names the file and columns it comes from). Paper: \\texttt{data-paper/}. Yours: \\texttt{data/}; "
            f"-- where the step was not run, $\\neq$ where the two differ. \\hfill {status}\\par\\medskip\n"
            "{\\scriptsize\\setlength{\\tabcolsep}{4pt}\n\\begin{longtable}{@{}p{0.47\\linewidth} l r r l@{}}\n"
            "\\toprule & Macro & Paper & Yours & \\\\\\midrule\\endhead\n" + "".join(rows) + "\\bottomrule\\end{longtable}}\n")


def build(variant, data_dir, preamble, names, work):
    """Compiles each figure on its own against `data_dir`; returns {name: cropped pdf, or the text
    shown in its place}."""
    root = work / variant
    (root / "plots" / "data").mkdir(parents=True)
    for f in PLOTS.glob("*.tex"):
        (root / "plots" / f.name).symlink_to(f)
    for f in data_dir.iterdir():
        (root / "plots" / "data" / f.name).symlink_to(f)
    # figures.tex's preamble reads the end-to-end numbers (for the paper's text), which only an
    # end-to-end run writes; no figure uses them.
    for name in NUMBER_FILES:
        if not (root / "plots" / "data" / name).exists():
            (root / "plots" / "data" / name).write_text("% not run\n")
    built = {}
    for n, name in enumerate(names):
        missing = [f for f in data_files(name) if not (data_dir / f).is_file()]
        if missing:
            built[name] = ("no paper data" if variant == "paper" else "not run") + " (no " + ", ".join(missing) + ")"
            if variant == "yours" and to_run(missing):
                built[name] += ". To collect it: " + to_run(missing) + ", then make compare"
            continue
        tex = root / f"{name}.tex"
        tex.write_text(f"{preamble}\\pagestyle{{empty}}\n\\begin{{document}}\n"
                       f"\\setcounter{{figure}}{{{n}}}\\setcounter{{table}}{{{n}}}\n"
                       f"\\input{{plots/{name}}}\n\\end{{document}}\n")
        ok = subprocess.run(["pdflatex", "-interaction=nonstopmode", "-halt-on-error", tex.name],
                            cwd=root, capture_output=True).returncode == 0
        if not ok:
            # The work directory is removed at the end: show the error now.
            log = (root / f"{name}.log").read_text(errors="replace")
            error = log[log.find("\n!"):][:800] if "\n!" in log else log[-800:]
            print(f"  {variant}: {name} did not build:\n{error}", file=sys.stderr)
            built[name] = "did not build"
            continue
        crop = root / f"{name}-crop.pdf"
        subprocess.run(["pdfcrop", "--margins", "6", f"{name}.pdf", crop.name], cwd=root, capture_output=True, check=True)
        built[name] = crop
    return built


def svg(pdf):
    """A cropped figure as an SVG data URI (pdftocairo, from poppler), so the page needs no files,
    and its width in points."""
    out = pdf.with_suffix(".svg")
    subprocess.run(["pdftocairo", "-svg", pdf.name, out.name], cwd=pdf.parent, capture_output=True, check=True)
    data = out.read_bytes()
    width = re.search(rb'<svg[^>]*\bwidth="([0-9.]+)', data)
    return "data:image/svg+xml;base64," + base64.b64encode(data).decode(), float(width.group(1)) if width else None


def write_html(names, built, statuses):
    """compare.html: the same as compare.pdf, as one static page with the figures embedded."""
    esc = html.escape
    def cell(variant, name):
        b = built[variant][name]
        if not isinstance(b, Path):
            return f'<p class="missing">{esc(b)}</p>'
        uri, width = svg(b)
        # At 1.8 times its size in the paper, at most the column's width.
        size = f' style="width:{width * 1.8:.0f}px"' if width else ""
        return f'<img src="{uri}" alt="{esc(name)}"{size}>'
    figs = "".join(
        f'<section><h2>{esc(name)}<span class="status {esc(statuses[name].replace(" ", "-"))}">{esc(statuses[name])}</span></h2>'
        f'<div class="pair"><div><h3>Paper (<code>data-paper/</code>)</h3>{cell("paper", name)}</div>'
        f'<div><h3>Yours (<code>data/</code>)</h3>{cell("yours", name)}</div></div></section>'
        for name in names)
    rows, status = number_rows()
    body = []
    for section, what, macro, theirs, ours, changed in rows:
        if section:
            body.append(f'<tr class="section"><td colspan="5">{esc(section)}</td></tr>')
        v = lambda x: "–" if x is None else esc(x)
        body.append(f'<tr{" class=differs" if changed else ""}><td>{esc(what)}</td><td><code>\\{esc(macro)}</code></td>'
                    f'<td>{v(theirs)}</td><td>{v(ours)}</td><td>{"≠" if changed else ""}</td></tr>')
    table = ("" if not rows else
             f'<section><h2>Numbers in the text<span class="status">{esc(status)}</span></h2>'
             "<p>Every number the text reports is a macro of <code>eval-numbers.tex</code> or <code>e2e-numbers.tex</code>, computed "
             "from the plot data in the same folder (<code>scripts/numbers_to_tex.py</code>; the comment after each macro names the "
             "file and columns it comes from). – where the step was not run, ≠ where the two differ.</p>"
             '<table><thead><tr><th></th><th>Macro</th><th>Paper</th><th>Yours</th><th></th></tr></thead><tbody>'
             + "".join(body) + "</tbody></table></section>")
    HTML.write_text(f"""<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>Pirsona: the paper's figures next to yours</title>
<style>
  body {{ font: 15px/1.45 system-ui, sans-serif; margin: 2rem auto; max-width: 90rem; padding: 0 1.5rem; color: #222; }}
  h2 {{ font-size: 1.05rem; display: flex; justify-content: space-between; border-top: 1px solid #ccc; padding-top: 1rem; }}
  h3 {{ font-size: .9rem; font-weight: normal; text-align: center; margin: 0 0 .5rem; }}
  .pair {{ display: grid; grid-template-columns: 1fr 1fr; gap: 2rem; align-items: start; }}
  .pair > div {{ text-align: center; }}
  .pair img {{ max-width: 100%; height: auto; background: #fff; }}
  .missing {{ font-style: italic; color: #555; text-align: center; }}
  .status {{ font-weight: normal; color: #555; }} .status.data-differs {{ color: #b35c00; }} .status.not-run {{ color: #888; }}
  table {{ border-collapse: collapse; width: 100%; font-size: .85rem; }}
  td, th {{ padding: .2rem .5rem; border-bottom: 1px solid #eee; text-align: left; }}
  td:nth-child(3), td:nth-child(4) {{ text-align: right; }}
  tr.section td {{ font-weight: 600; padding-top: .9rem; }} tr.differs td:nth-child(4) {{ font-weight: 600; }}
</style></head><body>
<h1>Figures: the paper's data next to yours</h1>
<p>Left: <code>scripts/plots/data-paper/</code>, the data behind the paper's figures. Right: <code>scripts/plots/data/</code>,
made only from your own runs (<code>make data</code>); a figure whose data you have not made yet is marked <em>not run</em>,
with the step that collects it. The same as <code>compare.pdf</code>; <code>make compare</code> remakes both.</p>
{figs}{table}
</body></html>
""")


def main():
    for tool in ("pdflatex", "pdfcrop"):
        if not shutil.which(tool):
            sys.exit(f"{tool} not found: install TeX Live (or use the Docker image, make docker)")
    if not VARIANTS["paper"].is_dir():
        sys.exit(f"no {VARIANTS['paper']}")
    VARIANTS["yours"].mkdir(exist_ok=True)  # nothing run yet: every figure is "not run"
    preamble, names = figures()
    with tempfile.TemporaryDirectory(prefix="pirsona-compare-") as tmp:
        work = Path(tmp)
        built = {v: build(v, d, preamble, names, work) for v, d in VARIANTS.items()}
        rows, statuses = [], {}
        for name in names:
            same = all(lines(VARIANTS["paper"] / f) == lines(VARIANTS["yours"] / f) for f in data_files(name))
            yours = built["yours"][name]
            paper = built["paper"][name]
            status = next((b.split(" (")[0] for b in (yours, paper) if isinstance(b, str)), "same data" if same else "data differs")
            statuses[name] = status
            cell = lambda v: (f"\\includegraphics[width=\\linewidth,height=0.38\\textheight,keepaspectratio]{{{built[v][name]}}}"
                              if isinstance(built[v][name], Path) else f"\\textit{{\\detokenize{{{built[v][name]}}}}}")
            rows.append(
                f"\\noindent\\textbf{{\\detokenize{{{name}}}}} \\hfill {status}\\par\\smallskip\n"
                f"\\noindent\\begin{{minipage}}[t]{{0.485\\linewidth}}\\centering\\small Paper (\\texttt{{data-paper/}})\\par\\smallskip {cell('paper')}\\end{{minipage}}\\hfill\n"
                f"\\begin{{minipage}}[t]{{0.485\\linewidth}}\\centering\\small Yours (\\texttt{{data/}})\\par\\smallskip {cell('yours')}\\end{{minipage}}\n"
                "\\par\\bigskip\\hrule\\bigskip\n")
        doc = work / "compare.tex"
        doc.write_text(
            "\\documentclass[10pt]{article}\n\\usepackage[letterpaper,landscape,margin=0.5in]{geometry}\n"
            "\\usepackage{graphicx}\n\\usepackage{longtable,booktabs}\n\\pagestyle{empty}\n\\begin{document}\n"
            "\\section*{Figures: the paper's data next to yours}\n"
            "Left: \\texttt{scripts/plots/data-paper/}, the data behind the paper's figures. "
            "Right: \\texttt{scripts/plots/data/}, made only from your own runs (\\texttt{make data}); "
            "a figure whose data you have not made yet is marked \\emph{not run}.\n\\bigskip\n\n"
            + "".join(rows) + numbers_section() + "\\end{document}\n")
        if subprocess.run(["pdflatex", "-interaction=nonstopmode", "-halt-on-error", doc.name],
                          cwd=work, capture_output=True).returncode != 0:
            sys.exit(f"compare.tex did not build:\n{(work / 'compare.log').read_text()[-2000:]}")
        OUT.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(work / "compare.pdf", OUT)
        print(OUT.relative_to(SCRIPTS.parent))
        if shutil.which("pdftocairo"):
            write_html(names, built, statuses)
            print(HTML.relative_to(SCRIPTS.parent))
        else:
            print("pdftocairo not found (poppler): no compare.html")


if __name__ == "__main__":
    main()
