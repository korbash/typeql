#!/usr/bin/env bash
# No network or cluster. Exercise the same lock lookup and hook as a release.
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd -P)
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
export KUBECONFIG=/dev/null HELM_CONFIG_HOME="$tmp/config" HELM_CACHE_HOME="$tmp/cache" HELM_DATA_HOME="$tmp/data"
sdk=$(printf 'a%.0s' {1..40})
head=$(printf 'b%.0s' {1..40})
digest=sha256:$(printf 'c%.0s' {1..64})
jq -n --arg rev "$sdk" --arg hash "${digest#*:}" \
    '{lock_version:1,source:"https://example.test/vendor/sdk",version:"0.3.0",revision:$rev,manifest_sha256:$hash}' >"$tmp/lock"
jq -n --slurpfile lock "$tmp/lock" --arg digest "$digest" \
    '{($lock[0].revision): {repository:"registry.example.com/typeql-server",digest:$digest,lock:$lock[0]}}' >"$tmp/catalog"
values() { bash "$here/model-release.sh" values "$tmp/catalog" "$1" "$2" "$head"; }
values "$tmp/lock" 17 >"$tmp/selected"
render() { helm template typeql "$here/typeql-server" -f "$here/tests/full.yaml" --set initialize=false -f "$tmp/selected" "$@"; }
render --is-upgrade >"$tmp/objects"
grep -q 'helm.sh/hook: pre-upgrade' "$tmp/objects"
grep -Fq '"--stage-pr", "17", "'$head'"' "$tmp/objects"
[[ $(grep -cF "@$digest" "$tmp/objects") == 2 ]]
[[ $(grep -cF "value: \"$sdk\"" "$tmp/objects") == 2 ]]
awk '/^---/{stage=0} /kind: Job/{stage=1} stage{print}' "$tmp/objects" >"$tmp/job"
grep -q 'restartPolicy: Never' "$tmp/job"
if grep -Eq 'secretKeyRef:|readinessProbe:|startupProbe:|livenessProbe:' "$tmp/job"; then exit 1; fi
if render >/dev/null 2>&1; then exit 1; fi
if render --is-upgrade --set server.pullRequests= >/dev/null 2>&1; then exit 1; fi
for field in manifest_sha256 version source revision; do
    jq --arg key "$field" '.[$key]="changed"' "$tmp/lock" >"$tmp/bad"
    if values "$tmp/bad" 17 >/dev/null 2>&1; then exit 1; fi
done
values "$tmp/lock" 0 >"$tmp/selected"
render --is-upgrade >"$tmp/adopt"
if grep -q 'kind: Job' "$tmp/adopt"; then exit 1; fi
# Simulate a trusted wake-up. A repeated event must not start another Job.
export work=$tmp
cat >"$tmp/kubectl" <<'STUB'
#!/usr/bin/env bash
set -eu
[[ "$1 $2" == '-n test' ]]
case "$3" in
    get) echo '{"items":[{"metadata":{"name":"model-typeql-server"}}]}' ;;
    exec) [[ "$4" == statefulset/model-typeql-server && "${!#}" == --next-release ]]
          cat "$work/next" ;;
    *) exit 1 ;;
esac
STUB
cat >"$tmp/helm" <<'STUB'
#!/usr/bin/env bash
set -eu
case "$1" in
    get) cat "$work/current" ;;
    status) echo '{"info":{"status":"deployed"}}' ;;
    upgrade) [[ "$2" == model && "$*" == *" --wait "* && "$*" != *" --atomic"* ]]
             cat >"$work/current"; echo upgrade >>"$work/actions" ;;
    *) exit 1 ;;
esac
STUB
chmod +x "$tmp/kubectl" "$tmp/helm"
cp "$tmp/selected" "$tmp/current"
reconcile() { PATH="$tmp:$PATH" bash "$here/model-release.sh" reconcile "$tmp/catalog" test model; }
echo null >"$tmp/next"
reconcile
[[ ! -e "$tmp/actions" ]]
jq -n --slurpfile pins "$tmp/lock" --arg head "$head" \
    '{number:17,head:$head,lock:$pins[0]}' >"$tmp/next"
reconcile
reconcile
[[ $(wc -l <"$tmp/actions") == 1 ]]
cmp <(values "$tmp/lock" 17) "$tmp/current"
jq '.lock.source="unapproved"' "$tmp/next" >"$tmp/replaced"
mv "$tmp/replaced" "$tmp/next"
if reconcile 2>/dev/null; then exit 1; fi
[[ $(wc -l <"$tmp/actions") == 1 ]]
echo 'pinned image, pre-upgrade job, adoption, invalid locks and duplicate events passed'
