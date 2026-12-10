# Entry points of the artifact. `make help` lists them; README.md ("Reproducing the results")
# says where each one runs and what it produces; scripts/run_all.sh --help has the options.

HEIGHT ?= 20

.PHONY: help local laptop server phone noir data figures compare paper docker docker-laptop clean

help:
	@echo "Try it:"
	@echo "  make local     start the system on this machine (HEIGHT=20), then open http://localhost:3400/bench/e2e"
	@echo "Reproduce, one command per place:"
	@echo "  make laptop    any laptop, ~20 min: tests, Vega proofs natively and in Chrome, end-to-end presence checks (RUNS=2 for a short run)"
	@echo "  make server    AVX512 server: the PIR protocol, database maintenance, Zcash comparison (HEIGHTS=\"20 22\" on 32 GB)"
	@echo "  make phone HOST=<ip-with-dashes>.sslip.io   end-to-end series on a phone, against a server with HTTPS"
	@echo "  make noir      optional: the Noir proofs of the appendix (needs nargo 1.0.0-beta.5)"
	@echo "Look at the results:"
	@echo "  make compare   scripts/plots/build/compare.pdf: each figure from the paper's data next to this checkout's"
	@echo "  make figures   scripts/plots/build/figures.pdf: every generated figure and table"
	@echo "  make data      only regenerate scripts/plots/data/ from the results in the repository"
	@echo "Container with the pinned toolchain:"
	@echo "  make docker    build the image;   make docker-laptop   run the laptop step inside it"

# The whole system on localhost, to try it with the software key or your own passkey or security key
# (see e2e/README.md). Builds e2e/ the first time.
local:
	@test -x e2e/pir/target/release/pir-server -a -d e2e/vega/pkg/web-mt -a -d e2e/pir/pkg/web -a -f e2e/widget/dist/bench-e2e.min.js \
	  || (cd e2e && npm install && npm run build)
	cd e2e && node scripts/run-local.js --height $(HEIGHT)

# Options of scripts/run_all.sh as variables: HEIGHTS="20 22", THREADS=12, RUNS=2, SKIP=database,zcash.
RUN_ARGS = $(if $(HEIGHTS),--heights "$(HEIGHTS)") $(if $(THREADS),--threads $(THREADS)) \
           $(if $(RUNS),--runs $(RUNS) --vega-runs $(RUNS)) $(if $(SKIP),--skip $(SKIP))

laptop:
	scripts/run_all.sh --laptop $(RUN_ARGS)

server:
	scripts/run_all.sh --server $(RUN_ARGS)

# Every end-to-end series the figures use (2^20 to 2^28 through the relay, 2^28 also direct) on
# a phone: open https://suite.$(HOST) on it and press Start. HOST resolves to this machine (e.g.
# 203-0-113-7.sslip.io), ports 80 and 443 open, Caddy installed; 2^26 and 2^28 need a large server.
# SERIES=--heights\ 20,22 for fewer; e2e/scripts/suite.js --help for the rest.
DEVICE ?= iphone17pro-safari
SERIES ?=
phone:
	@test -n "$(HOST)" || (echo "make phone HOST=<public host name of this machine> [DEVICE=$(DEVICE)]"; exit 2)
	cd e2e && node scripts/suite.js --external --public-host $(HOST) --device $(DEVICE) $(SERIES)

noir:
	scripts/run_all.sh --only noir,tables,figures

# The plot data from the stored results: the server runs in results/server/, the device proving
# times in results/ (*prove_results*), the end-to-end runs in e2e/results/. (After a server run of your own,
# scripts/run_all.sh --only tables,figures --fresh reads this checkout's Criterion output instead.)
# A browser proving run of this laptop (make laptop, results/laptop-chrome_vega_prove_results.json)
# replaces the paper's Apple M5 Pro recording in the computation-only latency figure.
PLOT_DEVICE ?= $(if $(wildcard results/laptop-chrome_vega_prove_results.json),laptop-chrome-vega)
data:
	python3 scripts/plots/gen_plot_data.py --benchmarks results/server/tables --zcash-tables results/server/tables $(if $(PLOT_DEVICE),--plot-device $(PLOT_DEVICE))
	python3 scripts/database_to_csv.py
	python3 scripts/e2e_to_csv.py

figures: data
	cd scripts && latexmk -pdf -quiet -interaction=nonstopmode -halt-on-error -outdir=plots/build plots/figures.tex
	@echo "scripts/plots/build/figures.pdf"

# Each figure built from scripts/plots/data-paper/ (the data in the paper) next to one from
# scripts/plots/data/ (regenerated from this checkout's results).
compare: data
	python3 scripts/plots/compare.py

# For the authors: copy the plot data into the paper (PAPER=../proof-of-person-paper);
# FIGURES=--figures also replaces the figure and table sources there.
PAPER ?= ../proof-of-person-paper
paper:
	scripts/export_to_paper.sh $(FIGURES) "$(PAPER)"

docker:
	docker build -t pirsona-artifact .

# Docker Desktop on Apple silicon presents performance and efficiency cores alike, and threads
# that land on efficiency cores slow the proofs down 2-4x: use the performance cores only.
DOCKER_THREADS ?= $(shell sysctl -n hw.perflevel0.physicalcpu 2>/dev/null)

docker-laptop: docker
	docker run --rm -v "$(CURDIR)":/artifact pirsona-artifact scripts/run_all.sh --laptop $(if $(DOCKER_THREADS),--threads $(DOCKER_THREADS))

clean:
	rm -rf scripts/plots/build
