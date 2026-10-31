.PHONY: gate build check test app-build app-check zed-check web web-build web-check run layout-check package cache
build:
	cargo run --manifest-path app/Cargo.toml --features dev --bin typeql-dev -- build
app-build:
	cargo run --manifest-path app/Cargo.toml --features dev --bin typeql-dev -- debug
app-check: app-build
	cargo test --manifest-path app/Cargo.toml
zed-check:
	cargo run --manifest-path app/Cargo.toml --features dev --bin typeql-dev -- zed
responsiveness-check:
	cargo test --manifest-path app/Cargo.toml --lib cold_start_tests -- --include-ignored --test-threads=1
	cargo test --release --manifest-path app/Cargo.toml --test responsiveness -- --ignored --test-threads=1 --nocapture
check:
	cargo run --manifest-path app/Cargo.toml --features dev --bin typeql-dev -- check
test: build
	bin/typeql --run spec/run.lua
web-build:
	npm --prefix web ci
	npm --prefix web run build
web:
	bin/typeql --web
web-check: zed-check
	cargo test --manifest-path app/Cargo.toml
	cargo build --manifest-path app/Cargo.toml --example explorer_fixture
	npm --prefix web test
	npm --prefix web run build
	npm --prefix web run test:e2e
run:
	bin/typeql --run "$(SCRIPT)" $(ARGS)
layout-check:
	cargo test --manifest-path app/Cargo.toml --test project_layout -- --ignored --nocapture
package:
	cargo run --manifest-path app/Cargo.toml --features dev --bin typeql-dev -- package
cache:
	cargo run --manifest-path app/Cargo.toml --features dev --bin typeql-dev -- cache

gate:
	cargo run --manifest-path app/Cargo.toml --features dev --bin typeql-dev -- gate
