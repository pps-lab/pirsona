# Entry points of the artifact. `make help` lists them; README.md ("Reproducing the results")
# says where each one runs and what it produces; scripts/run_all.sh --help has the options.

HEIGHT ?= 20

.PHONY: help local laptop server phone noir data compare paper paper-data docker docker-save docker-laptop clean

help:
	@echo "Try it:"
	@echo "  make local     start the system on this machine (HEIGHT=20), then open http://localhost:3400/bench/e2e"
	@echo "Reproduce, one command per place:"
	@echo "  make laptop    any laptop, ~20 min: Vega and Noir proofs in headless Chrome, Vega natively, tests (RUNS=2 for a short run)"
	@echo "  make server REMOTE=ubuntu@<address>   on a remote AVX512 Ubuntu server, set up over SSH: the PIR protocol per height,"
	@echo "                 database maintenance and rescaling, Zcash insertion (HEIGHTS=\"20 22\" on 32 GB); results fetched here"
	@echo "  make server    the same, on the server itself"
	@echo "  make phone REMOTE=ubuntu@<address>   on a phone, against that server (set up over SSH, HTTPS; results fetched here):"
	@echo "                 Vega and Noir proofs in the browser, then presence checks end to end on the constrained link"
	@echo "  make phone HOST=<ip-with-dashes>.sslip.io   the same, started on the server itself"
	@echo "Look at the results:"
	@echo "  make compare   scripts/plots/build/compare.pdf and compare.html: each figure from the paper's data next to this checkout's"
	@echo "  make data      only regenerate scripts/plots/data/ from your own runs"
	@echo "Container with the pinned toolchain:"
	@echo "  make docker    build the image;   make docker-laptop   run the laptop step inside it"

# The whole system on localhost, to try it with the software key or your own passkey or security key
# (see e2e/README.md). Builds e2e/ the first time.
local:
	@test -x e2e/pir/target/release/pir-server -a -d e2e/vega/pkg/web-mt -a -d e2e/pir/pkg/web -a -f e2e/widget/dist/bench-e2e.min.js -a -f e2e/vega/pkg/native/pop_vega.node \
	  || (cd e2e && npm install && npm run build)
	cd e2e && node scripts/run-local.js --height $(HEIGHT)

COMMA := ,
# Options of scripts/run_all.sh as variables: HEIGHTS="20 22", THREADS=12, RUNS=2, SKIP=database,zcash.
RUN_ARGS = $(if $(HEIGHTS),--heights "$(HEIGHTS)") $(if $(THREADS),--threads $(THREADS)) \
           $(if $(RUNS),--runs $(RUNS) --vega-runs $(RUNS)) $(if $(SKIP),--skip $(SKIP))

laptop:
	scripts/run_all.sh --laptop $(RUN_ARGS)

# REMOTE=ubuntu@<address>: on that Ubuntu machine instead, set up over SSH, with the results
# fetched back here (scripts/remote_server.sh; SSH_OPTS="-i key.pem" for ssh options).
# With REMOTE it also measures end to end from this machine's headless Chrome against the server,
# 2^20 to 2^28 through the relay on the constrained link (the appendix's laptop figure;
# SKIP=e2e leaves them out, SKIP=pir,database,zcash runs only them, the heights of HEIGHTS, or E2E_HEIGHTS).
server:
	scripts/run_all.sh --server $(if $(REMOTE),--remote $(REMOTE)) $(RUN_ARGS)

# Every end-to-end series the figures use (2^20 to 2^28 through the relay, 2^28 also direct) on
# a phone: open https://suite.$(HOST) on it and press Start. HOST resolves to this machine (e.g.
# 203-0-113-7.sslip.io), ports 80 and 443 open, Caddy installed; 2^26 and 2^28 need a large server.
# SERIES=--heights\ 20,22 for fewer; e2e/scripts/suite.js --help for the rest.
# REMOTE=ubuntu@<address>: the system on that Ubuntu machine instead, set up and started over SSH;
# it prints the address for the phone and fetches the results here when the suite ends
# (scripts/remote_phone.sh; FETCH=1 only fetches what is measured so far; SSH_OPTS="-i key.pem").
DEVICE ?= iphone17pro-safari
SERIES ?=
phone:
ifdef REMOTE
	DEVICE=$(DEVICE) scripts/remote_phone.sh $(REMOTE) $(if $(FETCH),--fetch-only) $(SERIES)
else
	@test -n "$(HOST)" || (echo "make phone REMOTE=ubuntu@<address>   or, on the server itself: make phone HOST=<its public host name> [DEVICE=$(DEVICE)]"; exit 2)
	cd e2e && node scripts/suite.js --external --public-host $(HOST) --device $(DEVICE) $(SERIES)
endif

# Only the Noir proofs of the appendix (full version), in headless Chrome (part of make laptop).
noir:
	scripts/run_all.sh --only noir,tables,figures

# The plot data from your own runs only: the server tables in scripts/ and zcash-pir/scripts/ and
# the database benchmark in target/criterion/ (make server), the device proving runs and native
# Vega results in results/ and the end-to-end runs in e2e/results/ (make server REMOTE=..., make phone). An
# output whose inputs you have not run is not written. The paper's runs are in results/paper/ and
# the plot data made from them in scripts/plots/data-paper/.
data:
	rm -rf scripts/plots/data && mkdir -p scripts/plots/data
	python3 scripts/plots/gen_plot_data.py
	python3 scripts/database_to_csv.py
	python3 scripts/e2e_to_csv.py
	python3 scripts/numbers_to_tex.py

# Each figure built from scripts/plots/data-paper/ (the data in the paper) next to one from
# scripts/plots/data/ (your runs; "not run" where you have none).
compare: data
	python3 scripts/plots/compare.py

# For the authors: copy the paper's plot data (scripts/plots/data-paper/, made by make paper-data)
# into the paper (PAPER=../proof-of-person-paper); FIGURES=--figures also replaces the figure and
# table sources there.
PAPER ?= ../proof-of-person-paper
paper:
	scripts/export_to_paper.sh $(FIGURES) "$(PAPER)"

# For the authors: remake scripts/plots/data-paper/ from the paper's runs in results/paper/, so
# the paper's plot data and the numbers of its text are a function of the stored results.
P = results/paper
PD = $(CURDIR)/scripts/plots/data-paper
paper-data:
	rm -rf $(PD) && mkdir -p $(PD)
	python3 scripts/plots/gen_plot_data.py --criterion $(P)/server/c8i-96x-2026-12-11/criterion \
	  --benchmarks $(P)/server/tables --zcash-tables $(P)/server/tables \
	  --device-results $(P) --vega-native $(P)/native_vega_results.json --e2e-results $(P)/e2e \
	  --pirsona-insertion $(P)/server/c8i-96x-2026-12-10b/criterion --out $(PD)
	python3 scripts/database_to_csv.py --criterion-dir $(P)/server/c8i-96x-2026-12-10b/criterion \
	  --rescaling-dir $(P)/server/c8i-96x-2026-12-14/criterion --out $(PD)/database-maintenance.csv
	python3 scripts/e2e_to_csv.py --e2e-results $(P)/e2e --out $(PD) --figure-height 28
	python3 scripts/numbers_to_tex.py --data $(PD)

docker:
	docker build -t pirsona-artifact .

# The image as a file, to upload next to the archive (scripts/make_archive.sh): docker load reads it.
DOCKER_ARCH ?= amd64
docker-save:
	docker build --platform linux/$(DOCKER_ARCH) -t pirsona-artifact .
	docker save pirsona-artifact | gzip > pirsona-artifact-$(DOCKER_ARCH).tar.gz

# Docker Desktop on Apple silicon presents performance and efficiency cores alike, and threads
# that land on efficiency cores slow the proofs down 2-4x: use the performance cores only.
DOCKER_THREADS ?= $(shell sysctl -n hw.perflevel0.physicalcpu 2>/dev/null)

docker-laptop: docker
	docker run --rm -v "$(CURDIR)":/artifact pirsona-artifact scripts/run_all.sh --laptop $(if $(DOCKER_THREADS),--threads $(DOCKER_THREADS))

clean:
	rm -rf scripts/plots/build
