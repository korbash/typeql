#!/usr/bin/env bash
# Open one verified SQLite release through the packaged server. The image
# check and the SDK integration test use the same source, rows and requests.
#   smoke.sh --image IMAGE PLATFORM SDK_JSON
#   smoke.sh --sdk /absolute/path/to/installed/sdk
set -euo pipefail

here=$(cd -- "$(dirname -- "$0")" && pwd -P)
die() { echo "typeql-server smoke: $*" >&2; exit 1; }
image='' server='' pid='' mounts=()
if [[ $# == 4 && $1 == --image ]]; then
    image=$2 platform=$3
    sdk=/opt/typeql/sdk
    api=0.0.0.0:8080
elif [[ $# == 2 && $1 == --sdk && $2 == /* ]]; then
    sdk=$2
    api=127.0.0.1:0
    unset TYPEQL_ROOT TYPEQL_STORE_FILE TYPEQL_LIBRARY_ROOT TYPEQL_REFRESH_SCOPE
    unset TYPEQL_REFRESH_FAIL TYPEQL_REFRESH_PAUSED_AT TYPEQL_REFRESH_SCHEMA_APPROVALS
else
    die "expected --image IMAGE PLATFORM SDK_JSON or --sdk /path/to/sdk"
fi
work=$(mktemp -d "${TMPDIR:-/tmp}/tq-server.XXXXXX")
work=$(cd "$work" && pwd -P)
state=$work/state export_dir=$work/export raw=$work/raw
cleanup() {
    if [[ -n $server ]]; then
        docker rm -f "$server" >/dev/null || true
    fi
    if [[ -n $pid ]]; then
        kill -TERM "$pid" 2>/dev/null || true
        wait "$pid" || true
    fi
    if [[ -z $image ]]; then
        for copy in "$state"/projects/*; do
            [[ -f $copy/typeql.json ]] || continue
            (cd "$copy" && "$sdk/bin/typeql" owner stop) || true
        done
    fi
    rm -rf -- "$work"
}
trap cleanup EXIT
trap 'exit 130' INT TERM
mkdir -p "$state" "$raw" "$export_dir/project"

# The same User history contract as the release integration test.
awk '$0 == "```lua history" { users=1; next }
     /^local DealState =/ { users=0 }
     /^local U = history.User$/ { users=1 }
     users && /^local H = history.Deal$/ { found=1; exit }
     users { print }
     END { exit !found }' "$here/../../docs/materialization-refresh.md" >"$export_dir/project/model.lua" ||
    die "cannot find the User history example"
sqlite3 -batch -bail "$raw/raw.db" <<'SQL'
CREATE TABLE SCHEMAS(source TEXT, schema_version INTEGER, version INTEGER,
    input_table TEXT, layout TEXT, columns TEXT, PRIMARY KEY(source,schema_version));
CREATE TABLE BATCHES(source TEXT, batch_id INTEGER, version INTEGER,
    schema_version INTEGER, kind TEXT, breaking INTEGER, published_at TEXT,
    parts TEXT, rows INTEGER, content_hash TEXT, PRIMARY KEY(source,batch_id,version));
CREATE TABLE USERS_DELETED(_batch_id INTEGER NOT NULL, id INTEGER NOT NULL, revision INTEGER NOT NULL);
CREATE TABLE USERS_V1(_batch_id INTEGER NOT NULL, id INTEGER NOT NULL, revision INTEGER NOT NULL, NAME TEXT NOT NULL);
WITH formats(version, t) AS (VALUES (0, 'USERS_DELETED'), (1, 'USERS_V1'))
INSERT INTO SCHEMAS
SELECT 'raw.USERS', 10 + version, version, t,
    json_group_object(name, json_object('type', type, 'nullable', json('false'))),
    json_group_object(name, name) FILTER (WHERE name NOT IN ('revision','_batch_id'))
FROM formats, pragma_table_info(t) GROUP BY version, t;
INSERT INTO USERS_V1 VALUES(1,91,1,'Ada');
SQL
cat >"$work/batch.json" <<'JSON'
{"source":"raw.USERS","generation":"initial","batch_id":1,"kind":"snapshot","parts":[
  {"version":0,"schema_version":10,"expected_rows":0},
  {"version":1,"schema_version":11,"expected_rows":1}]}
JSON

config=$work/config.json
repository=$export_dir
journal=$state
export TYPEQL_REFRESH_RAW=$raw/raw.db TYPEQL_REFRESH_DELIVERY=coordinated
if [[ -n $image ]]; then
    config=/etc/typeql-server/config/config.json
    repository=/etc/typeql-server/main
    journal=/var/lib/typeql-server
    export TYPEQL_REFRESH_RAW=/var/lib/typeql-raw/raw.db
    # The parent directory on the host remains private to this process.
    chmod 0755 "$export_dir"
    chmod 0777 "$state" "$raw" "$export_dir/project"
    chmod 0666 "$raw/raw.db"
    mounts=(
        --read-only --user 65532:65532 --cap-drop ALL --security-opt no-new-privileges
        --platform "$platform" --tmpfs /tmp:rw,mode=1777
        --mount "type=bind,source=$state,target=$journal"
        --mount "type=bind,source=$raw,target=/var/lib/typeql-raw"
        --mount "type=bind,source=$work/config.json,target=$config,readonly"
        --mount "type=bind,source=$export_dir,target=$repository,readonly"
        --env TYPEQL_REFRESH_RAW --env TYPEQL_REFRESH_DELIVERY
    )
fi
jq -n --arg sdk "$sdk" --arg journal "$journal" --arg repository "$repository" --arg api "$api" '{
  project:"image-check", profile:"sqlite",
  scope:{connection:"sqlite",role:"writer",policy:"all"},
  read_scope:{connection:"sqlite",role:"reader",policy:"all"},
  repository:($repository + "/main.json"),
  journal:($journal + "/typeql-server.sqlite"),
  adapter:($sdk + "/bin/typeql-refresh-sqlite"),
  data_tests:($sdk + "/bin/typeql-data-tests-sqlite"),
  listen:$api, loaders:[{token_env:"TYPEQL_CHECK_TOKEN",sources:["raw.USERS"]}]
}' >"$work/config.json"
chmod 0644 "$work/config.json" "$export_dir/project/model.lua"

# Operator commands run without networking. Only --check needs a token.
operator() {
    if [[ -n $image ]]; then
        docker run --rm --network none "${mounts[@]}" "${token_env[@]}" "$image" --config "$config" "$@"
    else
        "$sdk/bin/typeql-server" --config "$config" "$@"
    fi
}

unset TYPEQL_CHECK_TOKEN
token_env=()
token=$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n')
printf 'Authorization: Bearer %s\n' "$token" >"$work/auth"
with_loader() {
    local -a token_env=(--env TYPEQL_CHECK_TOKEN)
    TYPEQL_CHECK_TOKEN=$token operator "$@"
}
if with_loader --check 2>/dev/null || operator --status 2>/dev/null; then
    die "uninitialized journal accepted"
fi
[[ -z $(ls -A "$state") ]] || die "probe created installation state"
operator --init
[[ -f $state/typeql-server.sqlite ]] || die "--init did not create the journal"
before=$(find "$state" -mindepth 1 -printf '%f %s %T@\n' | sort)
if operator --init 2>/dev/null; then die "a second --init succeeded"; fi
[[ $(find "$state" -mindepth 1 -printf '%f %s %T@\n' | sort) == "$before" ]] ||
    die "repeated --init changed the installation"

# Read the package's own SDK metadata. A lock is generated by its CLI.
if [[ -n $image ]]; then
    # Store only transient owner files on tmpfs. The SQLite journal and
    # generation survive a full container restart on the mounted volume.
    mkdir "$state/projects"
    chmod 0755 "$state/projects"
    mounts+=(--tmpfs "$journal/projects:rw,mode=1777")
    metadata=$4
else
    metadata=$sdk/sdk.json
fi
jq --arg sdk "$sdk" '{library:$sdk,sdk:{source:"fixture",revision,version}}' "$metadata" >"$export_dir/project/typeql.json"
chmod 0644 "$export_dir/project/typeql.json"
if [[ -n $image ]]; then
    docker run --rm --network none --read-only --user 65532:65532 --cap-drop ALL \
        --security-opt no-new-privileges --platform "$platform" --tmpfs /tmp:rw,mode=1777 \
        --mount "type=bind,source=$export_dir/project,target=/project" \
        --workdir /project --entrypoint "$sdk/bin/typeql" "$image" lock >/dev/null
else
    (cd "$export_dir/project" && "$sdk/bin/typeql" lock >/dev/null)
fi
operator --attest image-check "$repository/project" >"$work/attestation.json"
tree=$(jq -er '.tree | select(test("^[a-f0-9]{64}$"))' "$work/attestation.json")
build=$(jq -er '.build_id | select(length > 0)' "$work/attestation.json")
mv "$export_dir/project" "$export_dir/$tree"
mv "$work/attestation.json" "$export_dir/main.json"
chmod 0644 "$export_dir/main.json"
if operator --check 2>/dev/null; then die "missing token accepted"; fi
with_loader --check

# Only the server process serves HTTP, on an ephemeral loopback port.
if [[ -n $image ]]; then
    server=$(TYPEQL_CHECK_TOKEN=$token docker run --detach "${mounts[@]}" \
        --env TYPEQL_CHECK_TOKEN --publish 127.0.0.1::8080 "$image")
    addr=$(docker port "$server" 8080/tcp)
else
    TYPEQL_CHECK_TOKEN=$token "$sdk/bin/typeql-server" --config "$config" >"$work/server.log" 2>&1 &
    pid=$!
    for ((attempt=0; attempt<100; attempt++)); do
        addr=$(sed -n 's/^typeql-server listening on //p' "$work/server.log")
        [[ -z $addr ]] || break
        sleep 0.1
    done
fi
[[ $addr =~ ^127\.0\.0\.1:[0-9]+$ ]] || die "no local server listener"
request() {
    curl --silent --noproxy '*' --output "$work/body" --write-out '%{http_code}' \
        --max-time 60 --request "$1" "${@:3}" "http://$addr$2" || true
}
for ((attempt=0; attempt<30; attempt++)); do
    [[ $(request GET /readyz) == 200 ]] && break
    sleep 1
done
[[ $(request GET /livez) == 200 && $(request GET /readyz) == 200 ]] || die "server not ready"
[[ $(request GET /status) == 200 ]] &&
    jq -e --arg build "$build" '.build_id == $build and .release_open == false' "$work/body" >/dev/null ||
    die "expected a pinned build without an open release"
publish=/api/v1/batches/publish
[[ $(request POST "$publish") == 401 ]] || die "missing token did not yield HTTP 401"
[[ $(request POST "$publish" -H 'Authorization: Bearer unknown-loader-token-0123456789abcdef') == 403 ]] ||
    die "unknown token did not yield HTTP 403"
for attempt in 1 2; do
    code=$(request POST "$publish" -H "@$work/auth" -H 'Content-Type: application/json' --data-binary "@$work/batch.json")
    [[ $code == 200 ]] || die "snapshot publication returned HTTP $code"
    jq -e '.status == "published" and .rows == 1 and (.parts | length) == 2' "$work/body" >/dev/null ||
        die "expected one published user in a two-part snapshot"
    if ((attempt == 1)); then
        cp "$work/body" "$work/receipt"
    else
        cmp "$work/body" "$work/receipt" || die "replayed publication changed the receipt"
    fi
done

# Fence the old instance before exercising the recovery and release paths.
if [[ -n $image ]]; then
    docker stop -t 60 "$server" >/dev/null
    [[ $(docker inspect --format '{{.State.ExitCode}}' "$server") == 0 ]] ||
        die "server did not stop cleanly on SIGTERM"
    docker logs "$server" >"$work/server.log" 2>&1
    docker rm "$server" >/dev/null
    server=''
else
    kill -TERM "$pid"
    wait "$pid"
    pid=''
fi
if grep -Fqf <(printf '%s\n' "$token") "$work/server.log"; then die "loader token logged"; fi

# No open release is possible unless both packaged executors ran. Check
# the actual generation too, so a ready server alone cannot pass the smoke.
operator --open-first >"$work/release"
jq -e '.commit == "image-check" and (.run_id | length) > 0 and (.slice | length) > 0' "$work/release" >/dev/null ||
    die "missing release verification evidence"
operator --open-first >"$work/replay"
cmp "$work/release" "$work/replay" || die "first release changed on retry"
operator --status >"$work/status"
jq -e --arg build "$build" '.active.build_id == $build and .pinned == null and .pending == null' "$work/status" >/dev/null ||
    die "expected the attested build and a completed refresh"
generation=("$state"/tq_release_*.sqlite)
[[ ${#generation[@]} == 1 && -f ${generation[0]} ]] || die "expected one generation"
[[ $(sqlite3 -readonly -batch -noheader "${generation[0]}" 'SELECT id,revision,NAME FROM USER_HISTORY') == '91|1|Ada' ]] ||
    die "USER_HISTORY differs from the original snapshot"
echo "typeql-server smoke passed: initialized once, published, replayed, refreshed, verified and opened"
