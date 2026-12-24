#!/usr/bin/env bash
# Static checks of the typeql-server chart: helm lint and helm template on
# valid values and on values broken one way at a time. Needs bash, helm,
# grep, awk, cmp and jq. Never contacts a cluster and
# ignores the user's helm configuration, plugins and repositories.
#
#   deploy/helm/test.sh
set -euo pipefail

here=$(cd -- "$(dirname -- "$0")" && pwd -P)
chart=$here/typeql-server
fixtures=$here/tests
kube=1.29.0
# Objects of the release "typeql".
server=typeql-typeql-server

command -v helm >/dev/null || {
    echo "test.sh: helm is required" >&2
    exit 2
}
work=$(mktemp -d "${TMPDIR:-/tmp}/tq-helm-test.XXXXXX")
trap 'rm -rf -- "$work"' EXIT
export KUBECONFIG=/dev/null
export HELM_CACHE_HOME=$work/helm/cache HELM_CONFIG_HOME=$work/helm/config
export HELM_DATA_HOME=$work/helm/data HELM_PLUGINS=$work/helm/plugins
export HELM_REGISTRY_CONFIG=$work/helm/registry.json
export HELM_REPOSITORY_CACHE=$work/helm/repository
export HELM_REPOSITORY_CONFIG=$work/helm/repositories.yaml

failures=0
pass() {
    printf 'ok    %s\n' "$1"
}
fail() {
    printf 'FAIL  %s\n' "$1"
    failures=$((failures + 1))
}

render() {
    local name=$1
    shift
    helm template typeql "$chart" --namespace typeql --kube-version "$kube" "$@" \
        >"$work/$name.yaml" 2>"$work/$name.err"
}

lint_args=()
if helm lint --help 2>/dev/null | grep -q -- '--kube-version'; then
    lint_args=(--kube-version "$kube")
fi
lint() {
    helm lint --strict "${lint_args[@]}" "$chart" "$@" >"$work/lint.out" 2>&1
}

has() {
    if grep -Eq -- "$3" "$2"; then pass "$1"; else fail "$1"; fi
}
lacks() {
    if grep -Eq -- "$3" "$2"; then fail "$1"; else pass "$1"; fi
}
# The variable's next line in the pod spec must be valueFrom.
from_secret() {
    if grep -A1 -E "^ +- name: $3\$" "$2" | grep -q 'valueFrom:'; then pass "$1"; else fail "$1"; fi
}
# The line after a match of $3 must match $4.
then_line() {
    if grep -A1 -E -- "$3" "$2" | grep -Eq -- "$4"; then pass "$1"; else fail "$1"; fi
}
kinds_of() {
    grep -E '^kind: ' "$1" | sort | tr '\n' ' '
}
# Prints the rendered object of kind $2 named $3.
doc_of() {
    awk -v kind="$2" -v want="$3" '
        function flush() { if (k && n) printf "%s", doc; doc = ""; k = 0; n = 0 }
        /^---/ { flush(); next }
        { doc = doc $0 "\n" }
        $0 == "kind: " kind { k = 1 }
        $0 == "  name: " want { n = 1 }
        END { flush() }' "$1"
}
# Prints config.json of the ConfigMap named $2.
config_of() {
    doc_of "$1" ConfigMap "$2" | awk '
        /^  config\.json: \|/ { inside = 1; next }
        inside && /^    / { print substr($0, 5); next }
        inside { exit }'
}

# Expects rendering of the values file $1 plus the override on stdin to fail
# with an error that mentions the pattern.
refuses_on() {
    local base=$1 name=$2 pattern=$3
    shift 3
    cat >"$work/$name.values.yaml"
    if render "$name" -f "$base" -f "$work/$name.values.yaml" "$@"; then
        fail "refuses $name: rendered without error"
    elif grep -Eqi -- "$pattern" "$work/$name.err"; then
        pass "refuses $name"
    else
        fail "refuses $name: unexpected error: $(cat "$work/$name.err")"
    fi
}
# The same on the minimal values.
refuses() {
    refuses_on "$fixtures/minimal.yaml" "$@"
}

for values in minimal full snowflake; do
    if lint -f "$fixtures/$values.yaml"; then
        pass "lint --strict accepts $values values"
    else
        fail "lint --strict rejects $values values: $(cat "$work/lint.out")"
    fi
done
if lint; then
    fail "lint accepts the chart without required values"
else
    pass "lint refuses the chart without required values"
fi

if render minimal -f "$fixtures/minimal.yaml" --set initialize=true; then
    r=$work/minimal.yaml
    kinds=$(kinds_of "$r")
    if [[ $kinds == 'kind: ConfigMap kind: ConfigMap kind: Job kind: Service kind: StatefulSet ' ]]; then
        pass "renders the server, its Service and ConfigMap, and the init hook"
    else
        fail "renders unexpected objects: $kinds"
    fi
    doc_of "$r" StatefulSet "$server" >"$work/sts.yaml"
    doc_of "$r" Job "$server-init" >"$work/job.yaml"
    s=$work/sts.yaml j=$work/job.yaml
    lacks "no hooks or volume templates create PVCs" "$r" 'kind: PersistentVolumeClaim|volumeClaimTemplates'
    for object in "$s" "$j"; do
        name=$(basename "$object" .yaml)
        has "$name: image pinned by digest" "$object" 'image: "registry\.example\.com/typeql-server@sha256:[0-9a-f]{64}"$'
        has "$name: non-root pod" "$object" 'runAsNonRoot: true'
        has "$name: read-only root filesystem" "$object" 'readOnlyRootFilesystem: true'
        has "$name: no privilege escalation" "$object" 'allowPrivilegeEscalation: false'
        has "$name: all capabilities dropped" "$object" 'drop: \["ALL"\]'
        has "$name: RuntimeDefault seccomp profile" "$object" 'type: RuntimeDefault'
        has "$name: no service account token" "$object" 'automountServiceAccountToken: false'
        has "$name: journal at /var/lib/typeql-server" "$object" 'mountPath: /var/lib/typeql-server$'
        has "$name: existing journal claim" "$object" 'claimName: "typeql-journal"$'
        has "$name: existing raw claim" "$object" 'claimName: "typeql-raw"$'
        then_line "$name: existing export claim mounted read-only" "$object" 'claimName: "typeql-main"$' 'readOnly: true$'
    done
    has "sts: one replica" "$s" '^  replicas: 1$'
    if [[ $(grep -c 'path: /livez$' "$s") == 2 ]]; then
        pass "sts: startup and liveness on /livez"
    else
        fail "sts: expected both startup and liveness on /livez"
    fi
    has "sts: readiness on /readyz" "$s" 'path: /readyz'
    lacks "sts: no init or command probes" "$s" 'initContainers|--init|--check|exec:'
    then_line "sts: raw path set by the chart" "$s" 'name: TYPEQL_REFRESH_RAW$' 'value: "/var/lib/typeql-raw/raw.db"$'
    then_line "sts: raw claim writable" "$s" 'claimName: "typeql-raw"$' 'readOnly: false$'
    then_line "sts: raw mount writable" "$s" 'mountPath: /var/lib/typeql-raw$' 'readOnly: false$'
    then_line "sts: export at /etc/typeql-server/main read-only" "$s" 'mountPath: /etc/typeql-server/main$' 'readOnly: true$'
    lacks "sts: no ConfigMap holds the export" "$s" '^ +name: typeql-main$'
    from_secret "sts: loader token from its Secret" "$s" TYPEQL_LOADER_EVENTS

    has "init: pre-install hook" "$j" '^    helm\.sh/hook: pre-install$'
    lacks "init: never on upgrade, rollback or delete" "$r" 'helm\.sh/hook: .*(upgrade|rollback|delete)'
    has "init: runs --init" "$j" 'args: \["--config", "/etc/typeql-server/config/config\.json", "--init"\]$'
    has "init: one attempt" "$j" '^  backoffLimit: 0$'
    has "init: no restart" "$j" '^      restartPolicy: Never$'
    has "init: failed Job kept for its log" "$j" 'hook-delete-policy: before-hook-creation,hook-succeeded$'
    lacks "init: no loader tokens" "$j" 'secretKeyRef|TYPEQL_LOADER'
    has "init: pod outside the Service selector" "$j" 'app\.kubernetes\.io/name: typeql-server-init$'
    then_line "init: raw claim read-only" "$j" 'claimName: "typeql-raw"$' 'readOnly: true$'
    then_line "init: raw mount read-only" "$j" 'mountPath: /var/lib/typeql-raw$' 'readOnly: true$'

    config_of "$r" "$server-config" >"$work/minimal.json"
    config_of "$r" "$server-init" >"$work/minimal-init.json"
    if [[ -s $work/minimal.json ]] && cmp -s "$work/minimal.json" "$work/minimal-init.json"; then
        pass "init: the server's exact config"
    else
        fail "init: config differs from the server's"
    fi
    has "config: fixed journal path" "$work/minimal.json" '"journal": "/var/lib/typeql-server/typeql-server\.sqlite"'
    has "config: SQLite profile" "$work/minimal.json" '"profile": "sqlite"'
    has "config: attestation in the mounted export" "$work/minimal.json" '"repository": "/etc/typeql-server/main/main\.json"'
    has "config: separate reader role" "$work/minimal.json" '"role": "reader"'
    has "config: IPv4 listener" "$work/minimal.json" '"listen": "0\.0\.0\.0:8080"'
    has "config: token by variable name" "$work/minimal.json" '"token_env": "TYPEQL_LOADER_EVENTS"'
    lacks "config: no Secret references" "$work/minimal.json" 'typeql-loader-events|secretKeyRef'
    has "config: packaged SQLite refresh executor by default" "$work/minimal.json" \
        '"adapter": "/opt/typeql/sdk/bin/typeql-refresh-sqlite"'
    has "config: packaged SQLite data-tests executor by default" "$work/minimal.json" \
        '"data_tests": "/opt/typeql/sdk/bin/typeql-data-tests-sqlite"'
    lacks "config: no data test period by default" "$work/minimal.json" 'data_tests_every'
    lacks "config: no PR adapter by default" "$work/minimal.json" 'pull_requests'
    if command -v jq >/dev/null; then
        if jq -e 'keys == ["adapter", "data_tests", "journal", "listen", "loaders", "profile", "project", "read_scope", "repository", "scope"]' \
            "$work/minimal.json" >/dev/null; then
            pass "config: JSON with exactly the server's fields"
        else
            fail "config: not JSON or unexpected fields"
        fi
        if jq -e '(.scope | keys) == ["connection", "policy", "role"]
                and (.read_scope | keys) == ["connection", "policy", "role"]
                and .read_scope.role != .scope.role' "$work/minimal.json" >/dev/null; then
            pass "config: complete writer and reader scopes with different roles"
        else
            fail "config: incomplete scopes or a shared role"
        fi
    fi
else
    fail "renders minimal values: $(cat "$work/minimal.err")"
fi

without_init() {
    local case_name=$1
    shift
    if render "$case_name" -f "$fixtures/minimal.yaml" "$@"; then
        local r=$work/$case_name.yaml
        lacks "$case_name: no init hook or managed PVC" "$r" 'helm.sh/hook|--init|kind: Job|volumeClaimTemplates|kind: PersistentVolumeClaim'
        has "$case_name: existing journal claim" "$r" 'claimName: "typeql-journal"$'
    else
        fail "renders $case_name: $(cat "$work/$case_name.err")"
    fi
}
without_init default
without_init reinstall --set initialize=false
without_init upgrade --is-upgrade --set initialize=true

if render full -f "$fixtures/full.yaml" --set initialize=true; then
    r=$work/full.yaml
    doc_of "$r" StatefulSet "$server" >"$work/full-sts.yaml"
    doc_of "$r" Job "$server-init" >"$work/full-job.yaml"
    s=$work/full-sts.yaml j=$work/full-job.yaml
    config_of "$r" "$server-config" >"$work/full.json"
    has "config: dual-stack listener" "$work/full.json" '"listen": "\[::\]:9090"'
    has "config: packaged refresh executor" "$work/full.json" '"adapter": "/opt/typeql/sdk/bin/typeql-refresh-sqlite"'
    has "config: packaged data-tests executor" "$work/full.json" '"data_tests": "/opt/typeql/sdk/bin/typeql-data-tests-sqlite"'
    has "config: data test period" "$work/full.json" '"data_tests_every": 3600'
    has "config: external trusted PR adapter" "$work/full.json" '"pull_requests": "/opt/queue/trusted-pr"'
    has "sts: trusted PR adapter mount" "$s" 'mountPath: /opt/queue$'
    then_line "sts: PR adapter read only" "$s" 'claimName: typeql-pr-adapter$' 'readOnly: true$'
    has "config: second loader" "$work/full.json" '"token_env": "TYPEQL_LOADER_USERS"'
    lacks "config: no Secret references" "$work/full.json" 'typeql-loader-|secretKeyRef'
    has "config: attestation file in the export" "$work/full.json" '"repository": "/etc/typeql-server/main/attestation\.json"'
    has "config: reader connection" "$work/full.json" '"connection": "sqlite-fixture-read"'
    has "sts: container port follows server.port" "$s" 'containerPort: 9090'
    for object in "$s" "$j"; do
        name=$(basename "$object" .yaml)
        then_line "$name: export from the existing claim, read-only" "$object" 'claimName: "typeql-main-export"$' 'readOnly: true$'
        has "$name: attached journal claim" "$object" 'claimName: "typeql-journal-ssd"$'
        has "$name: attached input claim" "$object" 'claimName: "typeql-raw-ssd"$'
        has "$name: all local volumes on the same node" "$object" 'kubernetes\.io/hostname: fixture-node$'
    done
    has "sts: image pull secret" "$s" '- name: registry-pull$'
    from_secret "sts: second loader token from its Secret" "$s" TYPEQL_LOADER_USERS
    has "sts: adapter setting" "$s" 'value: "/var/lib/typeql-raw/supplier\.sqlite"'
    has "sts: adapter time zone" "$s" 'value: "UTC"'
    has "sts: extra volume mounted" "$s" 'mountPath: /etc/certificates$'
    has "init: tolerates the server's taint" "$j" 'value: typeql$'
    has "init: image pull secret" "$j" '- name: registry-pull$'
    lacks "init: no extra volumes or adapter settings" "$j" 'certificates|TYPEQL_REFRESH|/opt/queue'
    if command -v jq >/dev/null; then
        if jq -e . "$work/full.json" >/dev/null; then pass "config: full values give JSON"; else fail "config: full values give invalid JSON"; fi
    fi
else
    fail "renders full values: $(cat "$work/full.err")"
fi

# The Snowflake profile is explicit and only for tests: one server, the
# connection from existing Secrets, owner.json read-only. SQLite stays the
# default.
for values in minimal full; do
    lacks "$values: no Snowflake settings without the snowflake block" "$work/$values.yaml" \
        'SNOWFLAKE_|TYPEQL_SERVER_SNOWFLAKE|TYPEQL_SERVER_LOADERS|typeql-refresh-snowflake|/etc/typeql-server/owner'
done
# The configuration agreed with the server, for the example values.
contract='{"project": "shop", "profile": "snowflake",
  "scope": {"connection": "writer", "role": "SERVER", "policy": "internal"},
  "read_scope": {"connection": "reader", "role": "READER", "policy": "all"},
  "repository": "/etc/typeql-server/main/main.json", "journal": "/var/lib/typeql-server/anchor",
  "adapter": "/opt/typeql/sdk/bin/typeql-refresh-snowflake", "listen": "0.0.0.0:8080",
  "loaders": [{"token_env": "TYPEQL_INPUT_TOKEN", "sources": ["RAW.USERS"]}],
  "data_tests_every": 3600, "snowflake_owner": "/etc/typeql-server/owner/owner.json",
  "snowflake": [{"database": "EXAMPLE", "control": "CONTROL", "source": "RAW",
    "writer": "DATA_1", "reader": "READ_1", "runs_schema": null}]}'
if render snowflake -f "$fixtures/snowflake.yaml" --set initialize=true; then
    r=$work/snowflake.yaml
    lacks "snowflake: no production owner variables in test mode" "$r" 'TYPEQL_SNOWFLAKE_(OWNER|VIEWS)'
    kinds=$(kinds_of "$r")
    if [[ $kinds == 'kind: ConfigMap kind: ConfigMap kind: Job kind: Service kind: StatefulSet ' ]]; then
        pass "snowflake: renders the server, its Service and ConfigMap, and the init hook"
    else
        fail "snowflake: renders unexpected objects: $kinds"
    fi
    lacks "snowflake: the chart creates no Secret or PVC" "$r" '^kind: (Secret|PersistentVolumeClaim)$|volumeClaimTemplates'
    doc_of "$r" StatefulSet "$server" >"$work/sf-sts.yaml"
    doc_of "$r" Job "$server-init" >"$work/sf-init.yaml"
    s=$work/sf-sts.yaml j=$work/sf-init.yaml
    for object in "$s" "$j"; do
        name=$(basename "$object" .yaml)
        has "$name: image pinned by digest" "$object" 'image: "registry\.example\.com/typeql-server@sha256:[0-9a-f]{64}"$'
        has "$name: non-root pod" "$object" 'runAsNonRoot: true'
        has "$name: read-only root filesystem" "$object" 'readOnlyRootFilesystem: true'
        has "$name: no privilege escalation" "$object" 'allowPrivilegeEscalation: false'
        has "$name: all capabilities dropped" "$object" 'drop: \["ALL"\]'
        has "$name: no service account token" "$object" 'automountServiceAccountToken: false'
        has "$name: working files on the existing claim" "$object" 'claimName: "typeql-journal"$'
        then_line "$name: export read-only" "$object" 'claimName: "typeql-main"$' 'readOnly: true$'
        then_line "$name: owner claim read-only" "$object" 'claimName: "typeql-owner"$' 'readOnly: true$'
        then_line "$name: owner.json mounted read-only" "$object" 'mountPath: /etc/typeql-server/owner$' 'readOnly: true$'
        lacks "$name: no SQLite input or other writable claim" "$object" 'typeql-raw|TYPEQL_REFRESH_RAW|readOnly: false'
        then_line "$name: test-only Snowflake mode" "$object" 'name: TYPEQL_SERVER_SNOWFLAKE$' 'value: "test"$'
        then_line "$name: guarded loaders" "$object" 'name: TYPEQL_SERVER_LOADERS$' 'value: "guarded"$'
        then_line "$name: serialized writers" "$object" 'name: TYPEQL_REFRESH_WRITERS$' 'value: "serialized"$'
        then_line "$name: coordinated delivery" "$object" 'name: TYPEQL_REFRESH_DELIVERY$' 'value: "coordinated"$'
        then_line "$name: registry in the input schema" "$object" 'name: TYPEQL_REFRESH_BATCHES$' 'value: "RAW\.BATCHES"$'
        then_line "$name: writer scope for the executors" "$object" 'name: TYPEQL_REFRESH_SCOPE$' 'role\\":\\"SERVER\\"'
        then_line "$name: database of the configuration" "$object" 'name: SNOWFLAKE_DATABASE$' 'value: "EXAMPLE"$'
        then_line "$name: control schema" "$object" 'name: SNOWFLAKE_SCHEMA$' 'value: "CONTROL"$'
        then_line "$name: role of the writer scope" "$object" 'name: SNOWFLAKE_ROLE$' 'value: "SERVER"$'
        for variable in SNOWFLAKE_ACCOUNT SNOWFLAKE_USER SNOWFLAKE_WAREHOUSE SNOWFLAKE_PRIVATE_KEY SNOWFLAKE_PRIVATE_KEY_PASSPHRASE; do
            from_secret "$name: $variable from its Secret" "$object" "$variable"
        done
    done
    has "sf-sts: one replica" "$s" '^  replicas: 1$'
    has "sf-sts: runs only the server" "$s" 'args: \["--config", "/etc/typeql-server/config/config\.json"\]$'
    lacks "sf-sts: no other command or step" "$s" 'command:|initContainers|--init|--check|--open-first|exec:'
    from_secret "sf-sts: loader token from its Secret" "$s" TYPEQL_INPUT_TOKEN
    has "sf-init: pre-install hook" "$j" '^    helm\.sh/hook: pre-install$'
    has "sf-init: runs --init" "$j" 'args: \["--config", "/etc/typeql-server/config/config\.json", "--init"\]$'
    has "sf-init: one attempt" "$j" '^  backoffLimit: 0$'
    lacks "sf-init: no loader tokens" "$j" 'TYPEQL_INPUT_TOKEN|typeql-input-token'
    config_of "$r" "$server-config" >"$work/snowflake.json"
    config_of "$r" "$server-init" >"$work/snowflake-init.json"
    if [[ -s $work/snowflake.json ]] && cmp -s "$work/snowflake.json" "$work/snowflake-init.json"; then
        pass "sf-init: the server's exact config"
    else
        fail "sf-init: config differs from the server's"
    fi
    has "sf-config: Snowflake profile" "$work/snowflake.json" '"profile": "snowflake"'
    has "sf-config: journal holds only working files" "$work/snowflake.json" '"journal": "/var/lib/typeql-server/anchor"'
    has "sf-config: packaged Snowflake executor" "$work/snowflake.json" '"adapter": "/opt/typeql/sdk/bin/typeql-refresh-snowflake"'
    has "sf-config: owner.json" "$work/snowflake.json" '"snowflake_owner": "/etc/typeql-server/owner/owner\.json"'
    lacks "sf-config: no async queue by default" "$work/snowflake.json" '"snowflake_queue":'
    lacks "sf-config: no data-tests executor" "$work/snowflake.json" '"data_tests":'
    lacks "sf-config: no Secret references" "$work/snowflake.json" 'typeql-snowflake|typeql-input-token|secretKeyRef'
    if command -v jq >/dev/null; then
        if jq -e --argjson want "$contract" '. == $want' "$work/snowflake.json" >/dev/null; then
            pass "sf-config: exactly the agreed configuration"
        else
            fail "sf-config: differs from the agreed configuration: $(jq -c . "$work/snowflake.json" 2>&1)"
        fi
        scope=$(grep -A1 -E '^ +- name: TYPEQL_REFRESH_SCOPE$' "$s" | sed -n 's/^ *value: //p')
        if jq -e --argjson env "$(printf '%s' "$scope" | jq -r .)" '.scope == $env' "$work/snowflake.json" >/dev/null 2>&1; then
            pass "sf-sts: TYPEQL_REFRESH_SCOPE is the writer scope"
        else
            fail "sf-sts: TYPEQL_REFRESH_SCOPE differs from the writer scope: $scope"
        fi
    fi
else
    fail "renders snowflake values: $(cat "$work/snowflake.err")"
fi

cat >"$work/sf-slots.values.yaml" <<'EOF'
snowflake:
  slots:
    - writer: DATA_1
      reader: READ_1
    - writer: DATA_2
      reader: READ_2
      runsSchema: RUNS_2
EOF
if render sf-queue -f "$fixtures/snowflake.yaml" --set snowflake.publishQueue=true; then
    config_of "$work/sf-queue.yaml" "$server-config" >"$work/sf-queue.json"
    has "sf-config: enable the asynchronous queue" "$work/sf-queue.json" '"snowflake_queue": true'
else
    fail "renders Snowflake with the asynchronous queue"
fi
if render sf-slots -f "$fixtures/snowflake.yaml" -f "$work/sf-slots.values.yaml"; then
    config_of "$work/sf-slots.yaml" "$server-config" >"$work/sf-slots.json"
    has "sf-config: later slot with its own schemas" "$work/sf-slots.json" '"writer": "DATA_2"'
    has "sf-config: later slot with its own runs schema" "$work/sf-slots.json" '"runs_schema": "RUNS_2"'
    if command -v jq >/dev/null; then
        if jq -e '[.snowflake[] | [.database, .control, .source, .writer, .reader, .runs_schema]]
                == [["EXAMPLE", "CONTROL", "RAW", "DATA_1", "READ_1", null],
                    ["EXAMPLE", "CONTROL", "RAW", "DATA_2", "READ_2", "RUNS_2"]]
                and all(.snowflake[]; keys == ["control", "database", "reader", "runs_schema", "source", "writer"])' \
            "$work/sf-slots.json" >/dev/null; then
            pass "sf-config: slots share the database, control and input schemas"
        else
            fail "sf-config: unexpected slots: $(jq -c .snowflake "$work/sf-slots.json" 2>&1)"
        fi
    fi
else
    fail "renders two Snowflake slots: $(cat "$work/sf-slots.err")"
fi

cat >"$work/sf-owner.values.yaml" <<'EOF'
snowflake:
  owner:
    claim: typeql-main
    directory: owner
EOF
if render sf-owner -f "$fixtures/snowflake.yaml" -f "$work/sf-owner.values.yaml" --set initialize=true; then
    for kind in StatefulSet Job; do
        case $kind in StatefulSet) object=$server ;; Job) object=$server-init ;; esac
        doc_of "$work/sf-owner.yaml" "$kind" "$object" >"$work/sf-owner-$kind.yaml"
        o=$work/sf-owner-$kind.yaml
        then_line "sf-owner $kind: own directory of the export claim" "$o" 'mountPath: /etc/typeql-server/owner$' 'subPath: "owner"$'
        then_line "sf-owner $kind: directory read-only" "$o" 'subPath: "owner"$' 'readOnly: true$'
        lacks "sf-owner $kind: no separate owner volume" "$o" 'typeql-owner|^ +- name: owner$'
        if [[ $(grep -c 'claimName: "typeql-main"$' "$o") == 1 ]]; then
            pass "sf-owner $kind: one read-only export volume"
        else
            fail "sf-owner $kind: expected one export volume"
        fi
    done
else
    fail "renders owner.json on the export claim: $(cat "$work/sf-owner.err")"
fi

grep -v 'privateKeyPassphrase' "$fixtures/snowflake.yaml" >"$work/sf-key.values.yaml"
if render sf-key -f "$work/sf-key.values.yaml"; then
    lacks "sf-key: passphrase only when configured" "$work/sf-key.yaml" 'SNOWFLAKE_PRIVATE_KEY_PASSPHRASE'
    from_secret "sf-key: private key from its Secret" "$work/sf-key.yaml" SNOWFLAKE_PRIVATE_KEY
else
    fail "renders an unencrypted key: $(cat "$work/sf-key.err")"
fi

cat >"$work/github.values.yaml" <<'EOF'
server:
  github:
    repository: owner/shop
    repository_id: 123
    app_id: 456
    installation_id: 789
    bot_id: 101
    private_key: /opt/github/app.pem
    project_tests: /opt/github/tests
    approvers: [102]
EOF
if render github -f "$fixtures/minimal.yaml" -f "$work/github.values.yaml"; then
    config_of "$work/github.yaml" "$server-config" >"$work/github.json"
    has "github: App settings" "$work/github.json" '"repository_id": 123'
    has "github: reference the installed key" "$work/github.json" '"private_key": "/opt/github/app.pem"'
    lacks "github: no legacy adapter" "$work/github.json" 'pull_requests'
    grep -A1 'mountPath: /etc/typeql-server/main' "$work/github.yaml" >"$work/github-mount"
    has "github: writable export on the service" "$work/github-mount" 'readOnly: false'
else
    fail "renders GitHub App settings: $(cat "$work/github.err")"
fi
if render duplicate-pr -f "$fixtures/minimal.yaml" -f "$work/github.values.yaml" --set server.pullRequests=/opt/queue/pr; then
    fail "accepted two PR adapters"
else
    has "github: cannot mix adapters" "$work/duplicate-pr.err" 'mutually exclusive'
fi

if render sf-pr -f "$fixtures/snowflake.yaml" --set server.pullRequests=/opt/queue/trusted-pr; then
    config_of "$work/sf-pr.yaml" "$server-config" >"$work/sf-pr.json"
    has "sf-config: optional trusted PR adapter" "$work/sf-pr.json" '"pull_requests": "/opt/queue/trusted-pr"'
else
    fail "renders a Snowflake PR adapter: $(cat "$work/sf-pr.err")"
fi

if render sf-upgrade -f "$fixtures/snowflake.yaml" --is-upgrade --set initialize=true; then
    lacks "sf-upgrade: no init hook" "$work/sf-upgrade.yaml" 'helm.sh/hook|--init|kind: Job'
    has "sf-upgrade: existing claim" "$work/sf-upgrade.yaml" 'claimName: "typeql-journal"$'
else
    fail "renders a Snowflake upgrade: $(cat "$work/sf-upgrade.err")"
fi

refuses missing-digest 'digest' <<'EOF'
image:
  digest: ""
EOF
refuses tag-instead-of-digest 'digest' <<'EOF'
image:
  digest: latest
EOF
refuses tagged-repository 'repository' <<'EOF'
image:
  repository: registry.example.com/typeql-server:1.0
EOF
refuses second-replica 'replicas' <<'EOF'
replicas: 2
EOF
refuses snowflake-profile 'profile' <<'EOF'
server:
  profile: snowflake
EOF
refuses non-boolean-initialize 'initialize' <<'EOF'
initialize: "yes"
EOF
refuses inline-token 'token' <<'EOF'
server:
  loaders:
    - tokenEnv: TYPEQL_LOADER_EVENTS
      sources: [raw.EVENTS]
      secret: {name: typeql-loader-events, key: token}
      token: 0123456789abcdef0123456789abcdef01234567
EOF
refuses lowercase-token-variable 'tokenEnv' <<'EOF'
server:
  loaders:
    - tokenEnv: loader-token
      sources: [raw.EVENTS]
      secret: {name: typeql-loader-events, key: token}
EOF
refuses duplicate-token-variable 'already set' <<'EOF'
server:
  loaders:
    - tokenEnv: TYPEQL_LOADER_EVENTS
      sources: [raw.EVENTS]
      secret: {name: typeql-loader-events, key: token}
    - tokenEnv: TYPEQL_LOADER_EVENTS
      sources: [raw.USERS]
      secret: {name: typeql-loader-users, key: token}
EOF
refuses token-in-server-variable 'already set' <<'EOF'
server:
  loaders:
    - tokenEnv: TYPEQL_REFRESH_SQLITE
      sources: [raw.EVENTS]
      secret: {name: typeql-loader-events, key: token}
EOF
refuses removed-secret-env 'secretEnv' <<'EOF'
secretEnv:
  - name: ADAPTER_DB_PASSWORD
    secret: {name: adapter-db, key: password}
EOF
refuses reserved-variable 'env[./]0[./]name' <<'EOF'
env:
  - name: TMPDIR
    value: /var/tmp
EOF
refuses reserved-server-variable 'env[./]0[./]name' <<'EOF'
env:
  - name: TYPEQL_SERVER_TICKET
    value: fixed
EOF
refuses credential-in-env 'env[./]0[./]name' <<'EOF'
env:
  - name: ADAPTER_DB_PASSWORD
    value: not-a-real-password
EOF
refuses fault-injection-variable 'env[./]0[./]name' <<'EOF'
env:
  - name: TYPEQL_REFRESH_FAIL
    value: execute
EOF
refuses duplicate-adapter-variable 'already set' <<'EOF'
env:
  - name: TZ
    value: UTC
  - name: TZ
    value: GMT
EOF
refuses env-value-from 'valueFrom' <<'EOF'
env:
  - name: TZ
    value: UTC
    valueFrom:
      secretKeyRef: {name: adapter-db, key: path}
EOF
refuses relative-adapter 'adapter' <<'EOF'
server:
  adapter: bin/refresh-sqlite
EOF
refuses wildcard-source 'sources' <<'EOF'
server:
  loaders:
    - tokenEnv: TYPEQL_LOADER_EVENTS
      sources: ["raw.*"]
      secret: {name: typeql-loader-events, key: token}
EOF
refuses unqualified-source 'sources' <<'EOF'
server:
  loaders:
    - tokenEnv: TYPEQL_LOADER_EVENTS
      sources: [EVENTS]
      secret: {name: typeql-loader-events, key: token}
EOF
refuses loader-without-sources 'sources' <<'EOF'
server:
  loaders:
    - tokenEnv: TYPEQL_LOADER_EVENTS
      sources: []
      secret: {name: typeql-loader-events, key: token}
EOF
refuses period-without-data-tests 'dataTests' <<'EOF'
server:
  dataTests: ""
  dataTestsEvery: 60
EOF
refuses missing-data-tests 'dataTests' <<'EOF'
server:
  dataTests: ""
EOF
refuses relative-data-tests 'dataTests' <<'EOF'
server:
  dataTests: tests/run
EOF
refuses project-pr-adapter 'pullRequests' <<'EOF'
server:
  pullRequests: /etc/typeql-server/main/queue
EOF
refuses relative-pr-adapter 'pullRequests' <<'EOF'
server:
  pullRequests: bin/queue
EOF
refuses unclean-pr-adapter 'pullRequests' <<'EOF'
server:
  pullRequests: /opt/../tmp/queue
EOF
refuses export-in-config-map 'configMap' <<'EOF'
export:
  configMap: typeql-main
EOF
refuses export-without-claim 'claim' <<'EOF'
export:
  claim: ""
EOF
refuses empty-adapter 'adapter' <<'EOF'
server:
  adapter: ""
EOF
refuses export-file-outside 'file' <<'EOF'
export:
  file: ../main.json
EOF
refuses missing-read-scope 'readScope' <<'EOF'
server:
  readScope: null
EOF
refuses shared-reader-role 'differ' <<'EOF'
server:
  readScope:
    role: writer
EOF
refuses incomplete-read-scope 'policy' <<'EOF'
server:
  readScope:
    policy: ""
EOF
# Trailing no-break space (UTF-8 C2 A0), which Rust's trim removes.
refuses padded-reader-role 'role' < <(printf 'server:\n  readScope:\n    role: "reader\302\240"\n')
refuses journal-override 'journal' <<'EOF'
server:
  journal: /data/typeql-server.sqlite
EOF
refuses missing-journal-claim 'claim' <<'EOF'
persistence:
  claim: ""
EOF
refuses missing-raw-claim 'claim' <<'EOF'
raw:
  claim: ""
EOF
refuses journal-as-raw 'distinct claims' <<'EOF'
raw:
  claim: typeql-journal
EOF
refuses raw-as-export 'distinct claims' <<'EOF'
export:
  claim: typeql-raw
EOF
refuses extra-journal 'reuse' <<'EOF'
extraVolumes:
  - name: other
    persistentVolumeClaim:
      claimName: typeql-journal
EOF
refuses raw-override 'env[./]0[./]name' <<'EOF'
env:
  - name: TYPEQL_REFRESH_RAW
    value: /data/raw.db
EOF
refuses raw-outside-claim 'file' <<'EOF'
raw:
  file: ../other.db
EOF
refuses shared-access-mode 'accessMode' <<'EOF'
persistence:
  accessMode: ReadWriteMany
EOF
refuses mount-inside-journal 'overlaps' <<'EOF'
extraVolumeMounts:
  - name: other
    mountPath: /var/lib/typeql-server/raw
EOF
refuses mount-over-parent 'overlaps' <<'EOF'
extraVolumeMounts:
  - name: other
    mountPath: /var/lib
EOF
refuses privileged-port 'port' <<'EOF'
server:
  port: 80
EOF
refuses padded-project 'project' <<'EOF'
server:
  project: " fixture"
EOF
refuses old-kubernetes 'kubeVersion' --kube-version 1.28.0 <<'EOF'
{}
EOF

# The Snowflake example broken one way at a time.
sf=$fixtures/snowflake.yaml
refuses_on "$sf" snowflake-block-with-sqlite 'profile' <<'EOF'
server:
  profile: sqlite
EOF
refuses_on "$sf" snowflake-invalid-queue 'publishQueue' <<'EOF'
snowflake:
  publishQueue: "true"
EOF
refuses_on "$sf" snowflake-invalid-mode 'mode' <<'EOF'
snowflake:
  mode: live
EOF
refuses_on "$sf" snowflake-inline-key 'privateKey' <<'EOF'
snowflake:
  credentials:
    privateKey: not-a-real-key
EOF
refuses_on "$sf" snowflake-without-key 'privateKey' <<'EOF'
snowflake:
  credentials:
    privateKey: null
EOF
refuses_on "$sf" snowflake-password 'password' <<'EOF'
snowflake:
  credentials:
    password: {name: typeql-snowflake, key: password}
EOF
refuses_on "$sf" snowflake-sqlite-adapter 'adapter' <<'EOF'
server:
  adapter: /opt/typeql/sdk/bin/typeql-refresh-sqlite
EOF
refuses_on "$sf" snowflake-data-tests 'dataTests' <<'EOF'
server:
  dataTests: /opt/typeql/sdk/bin/typeql-data-tests-sqlite
EOF
refuses_on "$sf" snowflake-sqlite-input 'claim' <<'EOF'
raw:
  claim: typeql-raw
EOF
refuses_on "$sf" snowflake-export-as-journal 'distinct' <<'EOF'
persistence:
  claim: typeql-main
EOF
refuses_on "$sf" owner-on-journal 'owner' <<'EOF'
snowflake:
  owner:
    claim: typeql-journal
EOF
refuses_on "$sf" owner-at-export-root 'directory' <<'EOF'
snowflake:
  owner:
    claim: typeql-main
EOF
refuses_on "$sf" owner-in-exported-tree 'directory' <<'EOF'
snowflake:
  owner:
    claim: typeql-main
    directory: 0b1f5a6c8e2d4f7a9c3e5b7d1f2a4c6e8b0d2f4a6c8e0b2d4f6a8c0e2b4d6f8a
EOF
refuses_on "$sf" owner-outside-claim 'directory' <<'EOF'
snowflake:
  owner:
    directory: ../owner
EOF
refuses_on "$sf" writer-in-input-schema 'distinct' <<'EOF'
snowflake:
  slots:
    - writer: RAW
      reader: READ_1
EOF
refuses_on "$sf" shared-slot-schema 'distinct' <<'EOF'
snowflake:
  slots:
    - writer: DATA_1
      reader: READ_1
    - writer: DATA_1
      reader: READ_2
EOF
refuses_on "$sf" shared-runs-schema 'distinct' <<'EOF'
snowflake:
  slots:
    - writer: DATA_1
      reader: READ_1
    - writer: DATA_2
      reader: READ_2
      runsSchema: CONTROL
EOF
refuses_on "$sf" lowercase-database 'database' <<'EOF'
snowflake:
  database: example
EOF
refuses_on "$sf" lowercase-role 'server/scope/role' <<'EOF'
server:
  scope: {connection: writer, role: server, policy: internal}
EOF
refuses_on "$sf" quoted-reader-role 'server/readScope/role' <<'EOF'
server:
  readScope: {connection: reader, role: '"Reader"', policy: all}
EOF
refuses_on "$sf" quoted-schema 'source' <<'EOF'
snowflake:
  source: RAW"; DROP
EOF
refuses_on "$sf" chart-owned-delivery 'already set' <<'EOF'
env:
  - name: TYPEQL_REFRESH_DELIVERY
    value: independent
EOF
refuses_on "$sf" chart-owned-registry 'already set' <<'EOF'
env:
  - name: TYPEQL_REFRESH_BATCHES
    value: OTHER.BATCHES
EOF
refuses_on "$sf" token-in-connection-variable 'already set' <<'EOF'
server:
  loaders:
    - tokenEnv: SNOWFLAKE_PRIVATE_KEY
      sources: [RAW.USERS]
      secret: {name: typeql-input-token, key: token}
EOF
refuses_on "$sf" extra-owner-volume 'reuse' <<'EOF'
extraVolumes:
  - name: owner
    emptyDir: {}
EOF
refuses_on "$sf" extra-owner-claim 'reuse' <<'EOF'
extraVolumes:
  - name: other
    persistentVolumeClaim:
      claimName: typeql-owner
EOF
refuses_on "$sf" mount-over-owner 'overlaps' <<'EOF'
extraVolumeMounts:
  - name: other
    mountPath: /etc/typeql-server/owner
EOF

# The gateway accepts a draft notification and operation polling only.
# Keep probes, detailed status and management paths off the public route.
for profile in full snowflake; do
    if render "gateway-$profile" -f "$fixtures/$profile.yaml" \
        --set batchIngress.host=batches.example.test,batchIngress.tlsSecret=batches-tls,batchIngress.issuer=example-le; then
        route="$work/route-$profile"
        doc_of "$work/gateway-$profile.yaml" Ingress "$server-batches" >"$route"
        has "$profile: Traefik" "$route" 'ingressClassName: traefik'
        has "$profile: TLS only" "$route" 'router.entrypoints: websecure'
        has "$profile: require TLS" "$route" 'router.tls: "true"'
        has "$profile: certificate" "$route" 'secretName: "batches-tls"'
        has "$profile: issuer" "$route" 'cert-manager.io/issuer: "example-le"'
        then_line "$profile: exact publication" "$route" 'path: /api/v1/batches/publish$' 'pathType: Exact'
        then_line "$profile: poll" "$route" 'path: /api/v1/operations/$' 'pathType: Prefix'
        [[ $(grep -c ' - path:' "$route") == 2 ]] || fail "$profile: unexpected public paths"
        [[ $(grep -c "name: $server$" "$route") == 2 ]] || fail "$profile: unexpected gateway backends"
        lacks "$profile: no internal endpoints or tokens" "$route" 'status|readyz|livez|tokenEnv|Bearer|secretKeyRef'
    else
        fail "$profile: gateway unavailable $(cat "$work/gateway-$profile.err")"
    fi
done
if render existing-tls -f "$fixtures/full.yaml" --set batchIngress.host=batches.example.test,batchIngress.tlsSecret=existing; then
    lacks 'existing certificate needs no issuer' "$work/existing-tls.yaml" 'cert-manager.io/issuer'
else
    fail 'gateway with pre-provisioned TLS'
fi
refuses no-batch-token 'loaders' <<'EOF'
server: {loaders: []}
batchIngress: {host: batches.example.test, tlsSecret: example}
EOF
refuses_on "$fixtures/full.yaml" no-batch-tls 'tlsSecret' <<'EOF'
batchIngress: {host: batches.example.test}
EOF
refuses_on "$fixtures/full.yaml" wildcard-batch-host 'host' <<'EOF'
batchIngress: {host: "*.example.test", tlsSecret: example}
EOF
refuses_on "$fixtures/full.yaml" custom-batch-path 'path' <<'EOF'
batchIngress: {host: batches.example.test, tlsSecret: example, path: /status}
EOF

if ((failures)); then
    echo "$failures chart check(s) failed" >&2
    exit 1
fi
bash "$here/tests/model-release.sh"
echo "all chart checks passed"
