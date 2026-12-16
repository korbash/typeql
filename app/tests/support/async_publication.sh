#!/usr/bin/env bash
# From the repository root, pass the path to one packaged SDK. This test
# runs the actual server and SQLite executors, without a test resolver.
set -euo pipefail
sdk=$(realpath "${1:?pass the path to a packaged SDK}")
server=$sdk/bin/typeql-server
work=$(mktemp -d)
work=$(realpath "$work")
export TYPEQL_REFRESH_RAW="$work/raw.sqlite" TYPEQL_REFRESH_DELIVERY=coordinated
export TYPEQL_SUITE_TOKEN=typeql-isolated-http-fixture-only-0001
unset TYPEQL_ROOT TYPEQL_STORE_FILE TYPEQL_REFRESH_SQLITE TYPEQL_REFRESH_SCOPE \
    TYPEQL_REFRESH_BATCHES TYPEQL_REFRESH_MAX_BATCHES TYPEQL_REFRESH_FAIL \
    TYPEQL_REFRESH_PAUSED_AT TYPEQL_REFRESH_SCHEMA_APPROVALS
state=$work/state
config=$work/config.json
source_dir=$work/project
main=$work/main.json
pid=
stop_server() {
    if [[ -n $pid ]]; then
        kill -TERM "$pid" || true
        wait "$pid" || true
        pid=
    fi
}
cleanup() {
    local rc=$?
    if [[ -n ${lock_pid:-} ]]; then
        kill -TERM "$lock_pid" 2>/dev/null || true
        wait "$lock_pid" || true
    fi
    stop_server
    for project in "$state"/projects/*; do
        [[ -d $project ]] || continue
        TYPEQL_ROOT="$project" "$sdk/bin/typeql" owner stop >/dev/null || rc=1
    done
    if (( rc )); then
        echo "Failed at line $failure. Fixture retained in $work" >&2
        tail -n 15 "$work/server.log" >&2 || true
    else
        rm -rf -- "$work"
    fi
    exit "$rc"
}
failure=unknown
trap 'failure=$LINENO' ERR
trap cleanup EXIT
mkdir "$state" "$source_dir"
jq --arg sdk "$sdk" '{library:$sdk,sdk:{version,revision,source:"fixture"}}' "$sdk/sdk.json" >"$source_dir/typeql.json"
# Match the history-only release fixture.
awk '/^```lua history$/ {part=1; next}
     /^local DealState =/ {part=0}
     /^local U = history.User$/ {part=1}
     /^local H = history.Deal$/ {exit}
     part' docs/materialization-refresh.md >"$source_dir/model.lua"
TYPEQL_ROOT="$source_dir" "$sdk/bin/typeql" lock >/dev/null
jq -n --arg main "$main" --arg state "$state" --arg sdk "$sdk" '{
    project:"async",profile:"sqlite",repository:$main,
    scope:{connection:"sqlite",role:"writer",policy:"all"},
    read_scope:{connection:"sqlite",role:"reader",policy:"all"},
    journal:($state+"/typeql-server.sqlite"),
    adapter:($sdk+"/bin/typeql-refresh-sqlite"),
    data_tests:($sdk+"/bin/typeql-data-tests-sqlite"),
    listen:"127.0.0.1:0",loaders:[{token_env:"TYPEQL_SUITE_TOKEN",sources:["raw.USERS"]}]
}' >"$config"
sqlite3 -bail "$TYPEQL_REFRESH_RAW" <<'SQL'
CREATE TABLE SCHEMAS(source,schema_version,version,input_table,layout,columns,
                      PRIMARY KEY(source,schema_version));
CREATE TABLE BATCHES(source,batch_id,version,schema_version,kind,breaking,
                      published_at,parts,rows,content_hash,PRIMARY KEY(source,batch_id,version));
CREATE TABLE USERS_DELETED(_batch_id INTEGER NOT NULL,id INTEGER NOT NULL,revision INTEGER NOT NULL);
CREATE TABLE USERS_V1(_batch_id INTEGER NOT NULL,id INTEGER NOT NULL,revision INTEGER NOT NULL,NAME TEXT NOT NULL);
WITH versions(v,t) AS (VALUES(0,'USERS_DELETED'),(1,'USERS_V1'))
INSERT INTO SCHEMAS SELECT 'raw.USERS',10+v,v,t,
    json_group_object(name,json_object('type',type,'nullable',json('false'))),
    json_group_object(name,name) FILTER (WHERE name NOT IN ('revision','_batch_id'))
FROM versions,pragma_table_info(t) GROUP BY v,t;
INSERT INTO USERS_V1 VALUES(1,91,1,'A'),(2,91,2,'B'),(3,91,3,'C'),(4,91,3,'D'),(5,91,5,'E');
SQL
"$server" --config "$config" --init
"$server" --config "$config" --attest main1 "$source_dir" >"$main"
tree=$(jq -er .tree "$main")
mv "$source_dir" "$work/$tree"
"$server" --config "$config" --check

start_server() {
    : >"$work/server.log"
    "$server" --config "$config" 2>"$work/server.log" &
    pid=$!
    for _ in {1..300}; do
        kill -0 "$pid"
        url=$(sed -n 's/^typeql-server listening on \(127\.0\.0\.1:[0-9][0-9]*\)$/http:\/\/\1/p' "$work/server.log")
        if [[ -n $url ]] && curl -q --noproxy '*' -fs "$url/readyz" >/dev/null; then return; fi
        sleep 0.1
    done
    return 1
}
http() {
    local key=$1 expected=$2 path=$3 code
    shift 3
    code=$(curl -q --noproxy '*' --max-time 25 -sS -D "$work/$key.headers" -o "$work/$key.json" \
        -w '%{http_code}' -H "Authorization: Bearer $TYPEQL_SUITE_TOKEN" "$@" "$url$path")
    if [[ $code != "$expected" ]]; then
        echo "HTTP $code for $key, expected $expected" >&2
        cat "$work/$key.json" >&2
        return 1
    fi
    if [[ $code == 202 ]]; then
        local id
        id=$(jq -er '.operation_id|select(test("^[a-f0-9]{32}$"))' "$work/$key.json")
        grep -iq "^location: /api/v1/operations/$id[[:space:]]*$" "$work/$key.headers"
        [[ $path != /api/v1/operations/* || $path == "/api/v1/operations/$id?"* ]]
    fi
}
post() {
    local key=$1 batch=$2 code=$3
    shift 3
    jq -nc --argjson n "$batch" '{
        source:"raw.USERS",generation:"initial",batch_id:$n,
        kind:(if $n==1 then "snapshot" else "delta" end),
        parts:[{version:0,schema_version:10,expected_rows:0},{version:1,schema_version:11,expected_rows:1}]
    }' >"$work/$key.request"
    http "$key" "$code" /api/v1/batches/publish --json "@$work/$key.request" "$@"
}
enqueue() { post "$1" "$2" 202 -H 'Prefer: respond-async'; }
poll() {
    local id
    id=$(jq -er .operation_id "$work/$1.json")
    http "$2" "$4" "/api/v1/operations/$id?wait=$3"
}
position() {
    local query="SELECT json_extract(receipt,'$.positions[0].version')
                 FROM _tq_heads JOIN _tq_runs USING(plan_id) WHERE address='USER_HISTORY'"
    for _ in {1..300}; do
        if [[ $(sqlite3 -readonly -cmd '.timeout 1000' "$db" "$query") == "$1" ]]; then
            echo "confirmed history position $1"
            return
        fi
        sleep 0.1
    done
    return 1
}
start_server
post initial 1 200
stop_server
"$server" --config "$config" --open-first >"$work/opened.json"
db=$state/tq_release_$(jq -er .release "$work/opened.json").sqlite
position 1
start_server
# The separate supplier connection delays publication while allowing
# reads. A second POST and both GETs must reach the server meanwhile.
coproc HOLD { exec sqlite3 -batch -bail "$TYPEQL_REFRESH_RAW"; }
lock_pid=$HOLD_PID
echo "BEGIN IMMEDIATE; SELECT 'held';" >&"${HOLD[1]}"
read -r -t 10 locked <&"${HOLD[0]}"
[[ $locked == held ]]
enqueue second 2
for _ in {1..50}; do
    poll second snapshot 0 202
    [[ $(jq -r .status "$work/snapshot.json") == checking ]] && break
    sleep 0.02
done
jq -e '.status=="checking"' "$work/snapshot.json" >/dev/null
enqueue third 3
[[ $(jq -r .operation_id "$work/second.json") != "$(jq -r .operation_id "$work/third.json")" ]]
poll third queued 0 202
jq -e '.status=="queued"' "$work/queued.json" >/dev/null
poll second done2 20 200 & second_pid=$!
poll third done3 20 200 & third_pid=$!
sleep 0.3
kill -0 "$second_pid" "$third_pid"
echo 'ROLLBACK;' >&"${HOLD[1]}"
echo '.quit' >&"${HOLD[1]}"
wait "$lock_pid"
lock_pid=
wait "$second_pid"
wait "$third_pid"
position 3

# Batch four conflicts with the already accepted third revision.
enqueue bad 4
poll bad rejected 20 422
jq -e '.violations[0].id==91 and .violations[0].revision==3' "$work/rejected.json" >/dev/null
enqueue fifth 5
poll fifth blocked 1 202
jq -e '.status=="queued"' "$work/blocked.json" >/dev/null
position 3
[[ $(sqlite3 -readonly "$TYPEQL_REFRESH_RAW" 'SELECT max(batch_id) FROM BATCHES') == 3 ]]
sqlite3 -bail "$TYPEQL_REFRESH_RAW" 'UPDATE USERS_V1 SET revision=4 WHERE _batch_id=4'
enqueue fourth 4
[[ $(jq -r .operation_id "$work/bad.json") != "$(jq -r .operation_id "$work/fourth.json")" ]]
poll fourth done4 20 200 & fourth_pid=$!
poll fifth done5 20 200
wait "$fourth_pid"
position 5
poll bad old 0 422
cmp "$work/old.json" "$work/rejected.json"
for n in 2 3 4 5; do
    jq -e --argjson n "$n" '.status=="published" and .batch_id==$n' "$work/done$n.json" >/dev/null
    post replay "$n" 200
    cmp "$work/replay.json" "$work/done$n.json"
done
[[ $(sqlite3 -readonly "$TYPEQL_REFRESH_RAW" 'SELECT count(*) FROM _tq_published') == 5 ]]
echo "PASS two concurrent GETs, ordered publications, blocked successor, corrected attempt and original receipts"

