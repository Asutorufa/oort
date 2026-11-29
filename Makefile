# `make build-release`: one self-contained oort-server binary with the web UI inside.
TARGET_DIR := $(or $(CARGO_TARGET_DIR),target)

.PHONY: build-release web

build-release: web
	cargo build --release -p oort-server --features embed-web
	@echo "Built: $(abspath $(TARGET_DIR))/release/oort-server"

web:
	cd web && npm ci && npm run build
