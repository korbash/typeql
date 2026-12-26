#!/usr/bin/env bash
# No network, cluster, real SDK store or container runtime.
set -euo pipefail
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
bash "$here/../tools/typeql-dev/test-sdk-install.sh"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
export TYPEQL_SDK_STORE=$work
rev=$(printf 'a%.0s' {1..40})
entry=$work/$rev
mkdir -p "$entry/sdk/bin"
for exe in typeql typeql-check typeql-refresh-snowflake typeql-server typeql-refresh-sqlite typeql-data-tests-sqlite; do
    touch "$entry/sdk/bin/$exe"
done
printf '{}\n' > "$entry/sdk/checksums.json"
verify() {
    printf '%s\n' "$1" > "$entry/sdk/sdk.json"
    (cd "$entry" && sha256sum sdk/bin/* sdk/*.json >SHA256SUMS)
    bash "$here/image/build.sh" verify --revision "$rev"
}
valid=$(jq -nc --arg rev "$rev" '{platform:"linux-x86_64",development:false,revision:$rev}')
[[ $(verify "$valid") == linux/amd64 ]]
if verify "{\"revision\":\"other\",${valid#\{}" >"$work/log" 2>&1; then
    echo "accepted duplicate revision in package metadata" >&2
    exit 1
fi
[[ $(verify "$(jq -S '.platform="linux-aarch64"' <<<"$valid")") == linux/arm64 ]]
for change in 'del(.revision)' '.revision="mismatch"' '.development=true' 'del(.development)' 'del(.platform)' '.platform="unknown"' '.,.'; do
    if verify "$(jq -c "$change" <<<"$valid")" >"$work/log" 2>&1; then
        echo "accepted invalid package metadata ($change)" >&2
        exit 1
    fi
done
echo 'OCI package metadata checks passed'
bash "$here/helm/test.sh"
