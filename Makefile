LUA ?= lua5.4
.PHONY: build check test native-build native-check app-build app-check zed-check web web-build web-check run layout-check package
build:
	cargo run --manifest-path app/Cargo.toml --features dev --bin typeql-dev -- build
native-build:
	cargo run --manifest-path app/Cargo.toml --features dev --bin typeql-dev -- native
app-build: native-build
	cargo build --manifest-path app/Cargo.toml
app-check: app-build
	cargo test --manifest-path app/Cargo.toml
native-check: native-build
	cargo test --manifest-path core/Cargo.toml
zed-check:
	cargo run --manifest-path app/Cargo.toml --features dev --bin typeql-dev -- zed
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
