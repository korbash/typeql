#!/usr/bin/env bash
# The release controller owns the catalog and chart. Only the lock comes
# from the PR. Never evaluate project values or run a command from the PR.
set -euo pipefail
umask 077
die() { echo "model release: $*" >&2; exit 1; }
# Check the original stream before jq collapses duplicate object keys.
unique_object() {
    jq --stream -ces '. as $events | [fromstream(.[])] | select(length==1)
        | .[0] | objects | select([tostream] == $events)'
}
# A trusted event receiver or timer invokes this mode. Take all selection
# inputs from the guarded pod, never from webhook fields or a branch name.
if [[ ${1-} == reconcile && $# == 4 ]]; then
    catalog=$2 ns=$3 release=$4
    [[ $ns =~ ^[a-z0-9][a-z0-9-]*$ && $release =~ ^[a-z0-9][a-z0-9-]*$ ]] || die 'invalid Helm target'
    workload=$(kubectl -n "$ns" get statefulsets \
        -l "app.kubernetes.io/instance=$release,app.kubernetes.io/name=typeql-server" -o json |
        jq -er 'select((.items|length)==1) | .items[0].metadata.name')
    next=$(kubectl -n "$ns" exec "statefulset/$workload" -c server -- \
        /opt/typeql/sdk/bin/typeql-server --config /etc/typeql-server/config/config.json --next-release)
    if [[ $next == null ]]; then echo "no approved release"; exit 0; fi
    next=$(unique_object <<<"$next") || die 'invalid release proposal'
    number=$(jq -er '.number | select(type=="number")' <<<"$next")
    head=$(jq -er '.head | select(type=="string")' <<<"$next")
    lock=$(mktemp)
    trap 'rm -f -- "$lock"' EXIT
    jq -ce '.lock | select(type=="object")' <<<"$next" >"$lock"
    bash "$0" upgrade "$catalog" "$lock" "$number" "$head" "$ns" "$release"
    exit 0
fi
[[ $# == 5 || $# == 7 ]] || die 'expected reconcile CATALOG NAMESPACE RELEASE or values|upgrade CATALOG LOCK PR HEAD [NAMESPACE RELEASE]'
mode=$1 catalog=$2 lock=$3 number=$4 head=$5
[[ $number =~ ^(0|[1-9][0-9]{0,8})$ && $head =~ ^[a-f0-9]{40}$ ]] || die 'invalid target'
[[ -f $catalog && -f $lock && ! -L $lock && $(wc -c <"$lock") -le 16384 ]] || die 'missing catalog or invalid lock'
# A trusted publisher binds the lock identity to the exact server image.
# Repository, digest, credentials and chart are never chosen by a PR.
pin=$(unique_object <"$lock") || die 'invalid lock'
requirement=$(jq -ce '{source,revision,version}' <<<"$pin")
sum=$(printf '%s' "$requirement" | sha256sum)
values=$(unique_object <"$catalog" | jq -ce --argjson pin "$pin" --arg sum "${sum%% *}" \
    --argjson number "$number" --arg head "$head" '
  select(($pin|keys)==["lock_version","manifest_sha256","revision","source","version"]
      and $pin.lock_version==1 and ($pin.revision|length==40 and test("^[0-9a-f]{40}$"))
      and $pin.manifest_sha256==$sum
      and ($pin.source|type=="string" and test("\\S"))
      and ($pin.version|type=="string" and test("\\S")))
  | .[$pin.revision] as $r
  | select($r.lock==$pin and ($r.digest|test("^sha256:[0-9a-f]{64}$"))
      and ($r.repository|type=="string" and length>0))
  | {image:{repository:$r.repository,digest:$r.digest},
     modelRelease:{sdk:$pin.revision,head:$head,number:$number,snowflake:($r.snowflake==true)}}') || die 'no approved image for this exact lock'
if [[ $mode == values && $# == 5 ]]; then printf '%s\n' "$values"; exit 0; fi
[[ $mode == upgrade && $# == 7 && $number != 0 ]] || die 'use values for initial adoption'
ns=$6 release=$7
[[ $ns =~ ^[a-z0-9][a-z0-9-]*$ && $release =~ ^[a-z0-9][a-z0-9-]*$ ]] || die 'invalid Helm target'
current=$(helm get values "$release" -n "$ns" -o json)
jq -e '.modelRelease.sdk|test("^[0-9a-f]{40}$")' <<<"$current" >/dev/null || die 'adopt managed releases first'
# The capability belongs to the publisher's record for this exact digest.
# Refuse before calling Helm, including when a previous release set it true
# and --reuse-values would otherwise retain that flag.
if jq -e '.server.profile=="snowflake" or .snowflake!=null' <<<"$current" >/dev/null; then
    jq -e '.server.profile=="snowflake" and .snowflake.mode=="production"' <<<"$current" >/dev/null ||
        die 'managed releases require a production Snowflake installation'
    jq -e '.modelRelease.snowflake==true' <<<"$values" >/dev/null ||
        die 'image is not approved for Snowflake releases'
fi
if jq -e --argjson selected "$values" '
  (.modelRelease + {snowflake:(.modelRelease.snowflake==true)}) == $selected.modelRelease and
  .image.repository == $selected.image.repository and
  .image.digest == $selected.image.digest' <<<"$current" >/dev/null; then
    # A previously interrupted Helm rollout still needs repair.
    if helm status "$release" -n "$ns" -o json | jq -e '.info.status=="deployed"' >/dev/null; then
        echo 'requested release already deployed'
        exit 0
    fi
fi
chart=$(cd "$(dirname "$0")" && pwd -P)/typeql-server
# Automatic rollback of a newly confirmed main would select an obsolete writer.
helm upgrade "$release" "$chart" -n "$ns" --reuse-values --set initialize=false \
    -f - --wait --timeout 125m <<<"$values"
