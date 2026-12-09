# Entry points for evaluating the artifact. `make help` lists them; scripts/run_all.sh has the
# options, README.md ("Evaluating the artifact") the expected output of each tier.

# Where the PIR and Zcash tables come from: the stored server runs by default, this checkout's
# after a fresh benchmark run (make data TABLES=scripts ZCASH_TABLES=zcash-pir/scripts
# DATABASE=--criterion-dir\ target/criterion).
TABLES ?= results/server/tables
ZCASH_TABLES ?= results/server/tables
DATABASE ?=
TOLERANCE ?= 0

HEIGHT ?= 20

.PHONY: help local quick reduced full maintenance laptop data claims claims-table figures paper docker docker-quick clean

help:
	@echo "make local      start the deployment on this machine (HEIGHT=20), then open http://localhost:3400/bench/e2e"
	@echo "make quick      ~15 min, laptop: build, tests, short end-to-end and Vega runs, tables, claims, figures"
	@echo "make reduced    AVX512 machine: the PIR protocol, Vega, end to end, at tree heights 20 and 22"
	@echo "make full       c8i.96xlarge: the PIR protocol at heights 20 to 28, Vega, end to end"
	@echo "make maintenance  AVX512: database maintenance and the Zcash comparison (stored runs otherwise)"
	@echo "make laptop     the parts that need no server, with full run counts"
	@echo "make data       regenerate scripts/plots/data/ from the results in the repository"
	@echo "make claims     check the paper's numbers against that data (TOLERANCE=0.25 after a re-run)"
	@echo "make figures    scripts/plots/build/figures.pdf: every generated figure and table"
	@echo "make paper      copy the plot data into the paper (PAPER=../proof-of-person-paper)"
	@echo "make docker     build the container image with the pinned toolchain"
	@echo "make docker-quick   run the quick tier inside it"

# The deployment on localhost, to try it with the software key or your own passkey or security key
# (see e2e/README.md). Builds e2e/ the first time.
local:
	@test -x e2e/pir/target/release/pir-server -a -d e2e/vega/pkg/web-mt -a -d e2e/pir/pkg/web -a -f e2e/widget/dist/bench-e2e.min.js \
	  || (cd e2e && npm install && npm run build)
	cd e2e && node scripts/run-local.js --height $(HEIGHT)

quick:
	scripts/run_all.sh --quick

reduced:
	scripts/run_all.sh --reduced

full:
	scripts/run_all.sh

maintenance:
	scripts/run_all.sh --maintenance

laptop:
	scripts/run_all.sh --laptop

data:
	python3 scripts/plots/gen_plot_data.py --benchmarks "$(TABLES)" --zcash-tables "$(ZCASH_TABLES)"
	python3 scripts/database_to_csv.py $(DATABASE)
	python3 scripts/e2e_to_csv.py

claims:
	python3 scripts/check_claims.py --tolerance $(TOLERANCE)

# CLAIMS.md is generated from the claim list, with the values currently in the repository.
claims-table:
	python3 scripts/check_claims.py --markdown > CLAIMS.md

figures: data
	cd scripts && latexmk -pdf -quiet -interaction=nonstopmode -halt-on-error -outdir=plots/build plots/figures.tex
	@echo "scripts/plots/build/figures.pdf"

# Copy the plot data into the paper (PAPER=../proof-of-person-paper); FIGURES=--figures also
# replaces the figure and table sources there.
PAPER ?= ../proof-of-person-paper
paper:
	scripts/export_to_paper.sh $(FIGURES) "$(PAPER)"

docker:
	docker build -t pirsona-artifact .

# Docker Desktop on Apple silicon presents performance and efficiency cores alike, and threads
# that land on efficiency cores slow the proofs down 2-4x: use the performance cores only.
DOCKER_THREADS ?= $(shell sysctl -n hw.perflevel0.physicalcpu 2>/dev/null)

docker-quick: docker
	docker run --rm -v "$(CURDIR)":/artifact pirsona-artifact scripts/run_all.sh --quick $(if $(DOCKER_THREADS),--threads $(DOCKER_THREADS))

clean:
	rm -rf scripts/plots/build
