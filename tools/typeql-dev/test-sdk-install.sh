#!/usr/bin/env bash
# No network, builds, real stores or model directories.
set -euo pipefail
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
cd "$tmp"
cp "$here/sdk-install.sh" install.sh
rev=$(printf 'a%.0s' {1..40})
old=$(printf 'b%.0s' {1..40})
mkdir -p "$rev/sdk" bin
stamp() {
    printf '{"version":"0.3.0","development":false,"revision":"%s","platform":"linux-x86_64"}\n' "$1" > "$rev/sdk/sdk.json"
    (cd "$rev" && sha256sum sdk/sdk.json >SHA256SUMS)
}
reject() {
    if "$@" >log 2>&1; then echo 'unexpected installation success' >&2; exit 1; fi
}
stamp "$rev"
while IFS=$'\t' read -r kind content; do
    printf '%s\n' "$content" > "consumer lock"
    if [[ $kind == reject ]]; then
        cp consumers consumers.bak
        echo previous > dest/marker
        reject sh install.sh --lock "consumer lock" dest
        cmp consumers consumers.bak
        test "$(cat dest/marker)" = previous
    else
        sh install.sh --lock "consumer lock" dest
        cmp "$rev/sdk/sdk.json" dest/sdk.json
    fi
done <"$here/sdk-lock-cases.tsv"
printf '{"revision":"%s","revision":"%s","development":false}\n' "$old" "$rev" > "$rev/sdk/sdk.json"
(cd "$rev" && sha256sum sdk/sdk.json >SHA256SUMS)
reject sh install.sh "$rev" dest
test "$(cat dest/marker)" = previous
stamp "$rev"
printf '{"extra":{"revision":"%s"},"revision":"%s"}\n' "$old" "$rev" > "consumer lock"
sh install.sh --lock "consumer lock" dest
test "$(cat consumers)" = "$tmp/consumer lock"
printf '{\n "revision": "%s"\n}\n' "$rev" > "consumer lock"
sh install.sh --lock "consumer lock" dest
test "$(wc -l < consumers)" -eq 1
echo previous > dest/marker
for content in '{}' '{"revision":1}' '{"revision":"main"}' '{"nested":{"revision":"'"$rev"'"}}' '{"revision":"'"$rev"'"} {}'; do
    printf '%s\n' "$content" > bad.lock
    reject sh install.sh --lock bad.lock dest
    test -f dest/marker
done
stamp "$old"
reject sh install.sh "$rev" dest
stamp "$rev"
# A failed second move must either restore the old directory or retain its
# exact contents at an explicitly reported recovery path.
cat > bin/mv <<'MV'
#!/bin/sh
for arg in "$@"; do
    case "$arg" in
        -*) continue ;;
        */.typeql-sdk-install.*/sdk) exit 73 ;;
        */.typeql-sdk-install.*/old) if [ "${FAIL_RESTORE:-}" = yes ]; then exit 74; fi ;;
    esac
    break
done
exec "$SYSTEM_MV" "$@"
MV
chmod +x bin/mv
export SYSTEM_MV
SYSTEM_MV=$(command -v mv)
reject env PATH="$tmp/bin:$PATH" sh install.sh "$rev" dest
test "$(cat dest/marker)" = previous
reject env FAIL_RESTORE=yes PATH="$tmp/bin:$PATH" sh install.sh "$rev" dest
saved=(.typeql-sdk-install.*/old)
test "$(cat "${saved[0]}/marker")" = previous
grep -Fq "${saved[0]}" log
# Multiple registrations, including a final line without a newline.
printf '%s' "$tmp/consumer lock" > consumers
cp "consumer lock" another.lock
sh install.sh --lock another.lock dest
test "$(wc -l < consumers)" -eq 2
grep -Fxq "$tmp/another.lock" consumers
grep -Fxq "$tmp/consumer lock" consumers
# Multiple installers atomically register their pins, even for one destination.
for i in 1 2 3 4; do
    cp "consumer lock" "$i.lock"
    sh install.sh --lock "$i.lock" dest >"$i.out" &
    pids[$i]=$!
done
for pid in "${pids[@]}"; do wait "$pid"; done
test "$(sort -u consumers | wc -l)" -eq 6
cmp "$rev/sdk/sdk.json" dest/sdk.json
# A broken registry must not displace a working installation.
sh install.sh "$rev" dest
echo preserved > dest/marker
mv consumers consumers.bak
mkdir consumers
reject sh install.sh --lock "consumer lock" dest
test "$(cat dest/marker)" = preserved
echo 'SDK installation checks passed'
