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
cases=$here/../../tools/typeql-dev/sdk-lock-cases.tsv
awk -F '\t' '$1=="v1" {print $2}' "$cases" >"$tmp/lock"
jq -n --slurpfile lock "$tmp/lock" --arg digest "$digest" \
    '{($lock[0].revision): {repository:"registry.example.com/typeql-server",digest:$digest,lock:$lock[0]}}' >"$tmp/catalog"
values() { bash "$here/model-release.sh" values "$tmp/catalog" "$1" "$2" "$head"; }
while IFS=$'\t' read -r kind content; do
    printf '%s\n' "$content" >"$tmp/candidate"
    if [[ $kind == v1 ]]; then
        values "$tmp/candidate" 17 >/dev/null
    elif values "$tmp/candidate" 17 >/dev/null 2>&1; then
        echo "accepted invalid deployment pin $content" >&2
        exit 1
    fi
done <"$cases"
# A matching catalog entry cannot make an invalid manifest digest valid.
jq '.manifest_sha256 = ("0" * 64)' "$tmp/lock" >"$tmp/bad"
jq --slurpfile pins "$tmp/bad" '.[] .lock = $pins[0]' "$tmp/catalog" >"$tmp/bad-catalog"
if bash "$here/model-release.sh" values "$tmp/bad-catalog" "$tmp/bad" 17 "$head" >/dev/null 2>&1; then
    echo "accepted mismatched manifest digest" >&2
    exit 1
fi
values "$tmp/lock" 17 >"$tmp/selected"
render() { helm template typeql "$here/typeql-server" -f "$here/tests/full.yaml" --set initialize=false -f "$tmp/selected" "$@"; }
render --is-upgrade >"$tmp/objects"
if grep -Eq 'TYPEQL_SNOWFLAKE_(OWNER|VIEWS)' "$tmp/objects"; then exit 1; fi
grep -q 'helm.sh/hook: pre-upgrade' "$tmp/objects"
grep -Fq '"--stage-pr", "17", "'$head'"' "$tmp/objects"
[[ $(grep -cF "@$digest" "$tmp/objects") == 2 ]]
[[ $(grep -cF "value: \"$sdk\"" "$tmp/objects") == 2 ]]
awk '/^---/{stage=0} /kind: Job/{stage=1} stage{print}' "$tmp/objects" >"$tmp/job"
grep -q 'restartPolicy: Never' "$tmp/job"
# pre-upgrade cannot read the still-active ConfigMap with the candidate image.
grep -q 'name: typeql-typeql-server-stage-1$' "$tmp/job"
if grep -q 'name: typeql-typeql-server-config$' "$tmp/job"; then exit 1; fi
awk '/^---/{save=0} /kind: ConfigMap/{save=1} save{print}' "$tmp/objects" >"$tmp/configmaps"
grep -q 'name: typeql-typeql-server-stage-1$' "$tmp/configmaps"
grep -q 'helm.sh/hook-weight: "-10"' "$tmp/configmaps"
grep -q '^immutable: true$' "$tmp/configmaps"
[[ $(grep -c 'config.json: |' "$tmp/configmaps") == 2 ]]
for key in TYPEQL_RELEASE_HEAD TYPEQL_RELEASE_SDK; do
    if render --is-upgrade --set "env[0].name=$key,env[0].value=spoof" >/dev/null 2>&1; then exit 1; fi
done
if grep -Eq 'secretKeyRef:|readinessProbe:|startupProbe:|livenessProbe:' "$tmp/job"; then exit 1; fi
if render >/dev/null 2>&1; then exit 1; fi
if render --is-upgrade --set server.pullRequests= >/dev/null 2>&1; then exit 1; fi
# Check both rendered pods against the production SDK's layout contract.
prod() {
    helm template typeql "$here/typeql-server" -f "$here/tests/snowflake-production.yaml" -f "$tmp/selected" --is-upgrade "$@"
}
# Validate each pod separately. A value present twice in one pod must not
# mask a missing or misdirected path in the other pod.
check_owner_paths() {
    local kind
    for kind in StatefulSet Job; do
        awk -v kind="$kind" '
            /^---/ {pod=0}
            /^kind: / {pod=($2==kind)}
            pod && $2=="name:" && $3=="TYPEQL_SNOWFLAKE_OWNER" {
                if (getline <= 0 || $1!="value:" || $2!="\"/etc/typeql-server/owner/owner.json\"") exit 1
                owner++
            }
            pod && $2=="name:" && $3=="TYPEQL_SNOWFLAKE_VIEWS" {
                if (getline <= 0 || $1!="value:" || $2!="\"/etc/typeql-server/owner/readback.json\"") exit 1
                views++
            }
            pod && $1=="mountPath:" && $2=="/etc/typeql-server/owner" {
                if (getline <= 0 || $1!="readOnly:" || $2!="true") exit 1
                mount++
            }
            END {if (owner!=1 || views!=1 || mount!=1) exit 1}
        ' "$1" || { echo "Invalid Snowflake owner paths in $kind ($1)" >&2; return 1; }
    done
}
if prod >/dev/null 2>&1; then exit 1; fi
prod --set modelRelease.snowflake=true >"$tmp/prod-objects"
check_owner_paths "$tmp/prod-objects"
for key in TYPEQL_SNOWFLAKE_OWNER TYPEQL_SNOWFLAKE_VIEWS; do
    # The values schema restricts env names. Loader tokens are checked by the template.
    if prod --set modelRelease.snowflake=true --set "env[0].name=$key,env[0].value=spoof" >/dev/null 2>&1; then exit 1; fi
    if prod --set modelRelease.snowflake=true --set "server.loaders[0].tokenEnv=$key" \
            --set 'server.loaders[0].sources[0]=LANDING.INPUT.USERS,server.loaders[0].secret.name=typeql-input-token,server.loaders[0].secret.key=token' \
            >/dev/null 2>"$tmp/refusal"; then exit 1; fi
    grep -Fq "$key is already set by the Snowflake profile" "$tmp/refusal"
done
for value in production trusted RUNTIME TECH LANDING.INPUT.BATCHES; do
    [[ $(grep -Fc "value: \"$value\"" "$tmp/prod-objects") == 2 ]]
done
awk '/^  config\.json: \|/ {cfg=1; next} cfg && /^    / {print substr($0,5); next} {cfg=0}' \
    "$tmp/prod-objects" | jq -se '
    length == 2 and .[0] == .[1] and all(.[];
        .snowflake == (["0123456789abcdef0123456789abcdef", "ffeeddccbbaa99887766554433221100"]
            | map({input:{database:"LANDING",schema:"INPUT"},
                   models:{database:"ANALYTICS",schema:"MODELS"},
                   tech:{database:"RUNTIME",schema:"TECH"},slot:.}))
        and .snowflake_owner == "/etc/typeql-server/owner/owner.json")' >/dev/null
awk '/^---/{stage=0} /kind: Job/{stage=1} stage{print}' "$tmp/prod-objects" >"$tmp/prod-job"
grep -Fq '"--stage-pr", "17", "'$head'"' "$tmp/prod-job"
grep -q 'name: SNOWFLAKE_PRIVATE_KEY' "$tmp/prod-job"
if grep -Eq 'typeql-input-token|typeql-server.sqlite|guarded|snapshot|TQ_RAW__' "$tmp/prod-job"; then exit 1; fi
# Identical schema names in separate databases are distinct. Also exercise
# a single database with three schemas, including the fully qualified registry.
prod --set modelRelease.snowflake=true,snowflake.models.schema=INPUT,snowflake.tech.schema=INPUT >/dev/null
prod --set modelRelease.snowflake=true,snowflake.input.database=RUNTIME,snowflake.models.database=RUNTIME \
     --set 'server.loaders[0].tokenEnv=TYPEQL_INPUT_TOKEN,server.loaders[0].sources[0]=RUNTIME.INPUT.USERS,server.loaders[0].secret.name=typeql-input-token,server.loaders[0].secret.key=token' >"$tmp/same"
[[ $(grep -Fc 'value: "RUNTIME.INPUT.BATCHES"' "$tmp/same") == 2 ]]
for bad in 'models=null' 'models=INPUT' 'input.schema=INFORMATION_SCHEMA' 'tech.database=null' \
        'input.schema=lowercase' 'tech.schema=A.B' 'models.extra=1' 'database=OLD' 'source=INPUT' 'control=TECH' \
        'models.database=LANDING,snowflake.models.schema=INPUT' 'tech.database=ANALYTICS,snowflake.tech.schema=MODELS' \
        'tech.database=LANDING,snowflake.tech.schema=INPUT' 'mode=test' 'slots[0]=abcd' \
        'slots[0]=0123456789abcdef0123456789abcdeF' 'slots[1]=0123456789abcdef0123456789abcdef'; do
    if prod --set modelRelease.snowflake=true --set "snowflake.$bad" >/dev/null 2>&1; then exit 1; fi
done
for field in manifest_sha256 version source revision; do
    jq --arg key "$field" '.[$key]="changed"' "$tmp/lock" >"$tmp/bad"
    if values "$tmp/bad" 17 >/dev/null 2>&1; then exit 1; fi
done
values "$tmp/lock" 0 >"$tmp/selected"
bootstrap() {
    helm template typeql "$here/typeql-server" -f "$here/tests/snowflake-production.yaml" --set initialize=true "$@"
}
if bootstrap >/dev/null 2>&1 || bootstrap -f "$tmp/selected" >/dev/null 2>&1; then exit 1; fi
bootstrap -f "$tmp/selected" --set modelRelease.snowflake=true >"$tmp/bootstrap"
check_owner_paths "$tmp/bootstrap"
grep -q '"--init"' "$tmp/bootstrap"
[[ $(grep -cF "value: \"$sdk\"" "$tmp/bootstrap") == 2 ]]
[[ $(grep -cF 'value: "LANDING.INPUT.BATCHES"' "$tmp/bootstrap") == 2 ]]
[[ $(grep -cF 'value: "RUNTIME"' "$tmp/bootstrap") == 2 ]]
if grep -q -- '--stage-pr' "$tmp/bootstrap"; then exit 1; fi
if bootstrap -f "$tmp/selected" --set modelRelease.snowflake=true,modelRelease.number=17 >/dev/null 2>&1; then exit 1; fi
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
# Servers installed with the previous chart lack a Snowflake capability.
# A duplicate SQLite event still must not start another rollout.
jq 'del(.modelRelease.snowflake)' "$tmp/current" >"$tmp/legacy"
cp "$tmp/legacy" "$tmp/current"
reconcile
[[ $(wc -l <"$tmp/actions") == 1 ]]
jq '.lock.source="unapproved"' "$tmp/next" >"$tmp/replaced"
mv "$tmp/replaced" "$tmp/next"
if reconcile 2>/dev/null; then exit 1; fi
[[ $(wc -l <"$tmp/actions") == 1 ]]
# Old records and a PR-supplied feature flag cannot authorize a Snowflake image.
jq '.server.profile="snowflake"|.snowflake.mode="production"|.modelRelease.snowflake=true' "$tmp/current" >"$tmp/sf-current"
cp "$tmp/sf-current" "$tmp/current"
jq --slurpfile pins "$tmp/lock" '.lock=$pins[0] | .snowflake=true | .number=18' "$tmp/next" >"$tmp/prod"
cp "$tmp/prod" "$tmp/next"
if reconcile 2>/dev/null; then exit 1; fi
jq 'map_values(.snowflake="true")' "$tmp/catalog" >"$tmp/record"
cp "$tmp/record" "$tmp/catalog"
if reconcile 2>/dev/null; then exit 1; fi
[[ $(wc -l <"$tmp/actions") == 1 ]]
jq 'map_values(.snowflake=true)' "$tmp/catalog" >"$tmp/record"
cp "$tmp/record" "$tmp/catalog"
reconcile
[[ $(wc -l <"$tmp/actions") == 2 ]]
jq -e '.modelRelease.snowflake==true and .modelRelease.number==18' "$tmp/current" >/dev/null
jq '.snowflake.mode="test"' "$tmp/sf-current" >"$tmp/current"
if reconcile 2>/dev/null; then exit 1; fi
[[ $(wc -l <"$tmp/actions") == 2 ]]
echo 'pinned image, pre-upgrade config and job, adoption, Snowflake approval, invalid locks and duplicate events passed'
