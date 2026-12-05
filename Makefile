# `make build-release`: one self-contained oort-server binary with the web UI and tray inside.
# `make macos-app` (macOS only): that binary wrapped as `Oort.app`.
TARGET_DIR := $(or $(CARGO_TARGET_DIR),target)

.PHONY: build-release macos-app web

build-release: web
	cargo build --release -p oort-server --features embed-web,tray
	@echo "Built: $(abspath $(TARGET_DIR))/release/oort-server"

macos-app: build-release
	packaging/macos/build-app.sh "$(TARGET_DIR)/release/oort-server" "$(TARGET_DIR)/release"

web:
	cd web && npm ci && npm run build
