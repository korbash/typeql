.PHONY: deploy-check gate build check test app-build app-check zed-check web web-build web-check run layout-check package cache
deploy-check:
	bash deploy/test.sh
build:
	cargo run --manifest-path tools/typeql-dev/Cargo.toml -- build
app-build:
	cargo run --manifest-path tools/typeql-dev/Cargo.toml -- debug
app-check: app-build
	cargo test --manifest-path app/Cargo.toml
zed-check:
	cargo run --manifest-path tools/typeql-dev/Cargo.toml -- zed
responsiveness-check:
	cargo test --manifest-path app/Cargo.toml --lib cold_start_tests -- --include-ignored --test-threads=1
check:
	cargo run --manifest-path tools/typeql-dev/Cargo.toml -- check
test: build
	cargo test --manifest-path app/Cargo.toml --lib lua_worker::sdk_specs::sdk_specs -- --exact --ignored --nocapture --test-threads=1
web-build:
	npm --prefix web ci
	npm --prefix web run build
web:
	bin/typeql --web
web-check: zed-check
	cargo test --manifest-path app/Cargo.toml
	npm --prefix web test
	npm --prefix web run build
	npm --prefix web run test:e2e
run:
	bin/typeql --run "$(SCRIPT)" $(ARGS)
layout-check:
	cargo test --manifest-path app/Cargo.toml --test integration -- --ignored --nocapture --exact project_layout::separate_project_runtime
package:
	cargo run --manifest-path tools/typeql-dev/Cargo.toml -- package
cache:
	cargo run --manifest-path tools/typeql-dev/Cargo.toml -- cache

gate:
	cargo run --manifest-path tools/typeql-dev/Cargo.toml -- gate
