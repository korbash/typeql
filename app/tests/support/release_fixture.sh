#!/usr/bin/env bash
# Run from the SDK root. Nothing is installed or published to the SDK store.
set -euo pipefail
export TYPEQL_EMBEDDED_SDK_REVISION=0123456789abcdef0123456789abcdef01234567
sandbox=$(mktemp -d)
trap 'rm -rf -- "$sandbox"' EXIT
export TYPEQL_RELEASE_TEST_SDK="$sandbox/sdk"
export TYPEQL_REFRESH_RAW="$sandbox/raw.sqlite"
export TYPEQL_REFRESH_DELIVERY=coordinated
mkdir "$TYPEQL_RELEASE_TEST_SDK"
cp -R lua "$TYPEQL_RELEASE_TEST_SDK/"
jq --arg rev "$TYPEQL_EMBEDDED_SDK_REVISION" '.development=false | .revision=$rev' sdk.json > "$TYPEQL_RELEASE_TEST_SDK/sdk.json"
(
    cd "$TYPEQL_RELEASE_TEST_SDK"
    find sdk.json lua -type f -print0 | sort -z | xargs -0 sha256sum |
        jq -Rn '[inputs | {key:.[66:],value:.[0:64]}] | from_entries' >checksums.json
)
TYPEQL_EMBEDDED_SDK_CHECKSUMS=$(sha256sum "$TYPEQL_RELEASE_TEST_SDK/checksums.json" | cut -d ' ' -f1)
export TYPEQL_EMBEDDED_SDK_CHECKSUMS
cargo build --manifest-path app/Cargo.toml --features sql-check \
    --bin typeql-lsp --bin typeql-server --bin typeql-refresh-sqlite --bin typeql-data-tests-sqlite \
    --example refresh_sqlite --example data_tests_sqlite
for name in typeql-lsp typeql-server typeql-refresh-sqlite typeql-data-tests-sqlite; do
    binary="app/target/debug/$name"
    test "$("$binary" --sdk-revision)" = "$TYPEQL_EMBEDDED_SDK_REVISION"
    test "$("$binary" --sdk-checksums)" = "$TYPEQL_EMBEDDED_SDK_CHECKSUMS"
done
cargo test --manifest-path app/Cargo.toml --features sql-check --lib release::tests::first_open_with_the_real_owner_and_sqlite_executors -- --exact --ignored --nocapture
export TYPEQL_REFRESH_RAW="$sandbox/suite-raw.sqlite"
export TYPEQL_SUITE_TOKEN=typeql-isolated-http-fixture-only-0001
cargo test --manifest-path app/Cargo.toml --features sql-check --lib release::tests::suite::publish_and_deploy_with_two_branches -- --exact --ignored --nocapture
