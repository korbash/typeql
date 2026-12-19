#!/bin/sh
# Install a TypeQL SDK package from the local revision-keyed store.
# Builds nothing. Requires sh, GNU coreutils, find, awk, grep, jq and flock.
#
#   install.sh --lock path/to/typeql.lock DEST
#   install.sh <40-character revision> DEST
#
# The store is the directory holding this script (written there by
# `typeql-dev sdk promote`). With --lock the lock file is registered in the
# store's `consumers` list so pruning keeps its pinned revision.
set -eu

usage() {
    echo "usage: $0 --lock path/to/typeql.lock DEST | $0 <revision> DEST" >&2
    exit 2
}
die() {
    echo "typeql sdk install: $*" >&2
    exit 1
}

store=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
command -v jq >/dev/null || die 'jq is required'
command -v flock >/dev/null || die 'flock is required'
# Match the Rust store lock. Never let prune race checksum, copy or registration.
exec 9<"$store"
flock -x 9 || die "cannot lock $store"
lock=
case ${1-} in
--lock)
    [ $# -eq 3 ] || usage
    lock=$2
    dest=$3
    [ -f "$lock" ] || die "lock file not found: $lock"
    revision=$(jq -ser 'select(length==1) | .[0] | objects | .revision | strings |
        select(length==40 and test("^[0-9a-f]{40}$"))' <"$lock") ||
        die "expected a single lock with a full revision in $lock"
    ;;
-h | --help | '') usage ;;
*)
    [ $# -eq 2 ] || usage
    revision=$1
    dest=$2
    ;;
esac

case $revision in
*[!0-9a-f]*) die "revision must be a full lowercase commit id: $revision" ;;
esac
[ ${#revision} -eq 40 ] || die "revision must be a full 40-character commit id: $revision"

entry=$store/$revision
if [ ! -d "$entry/sdk" ]; then
    {
        echo "typeql sdk install: revision $revision is not in $store"
        echo "available revisions:"
        found=
        for d in "$store"/*/; do
            name=$(basename "$d")
            case $name in
            *[!0-9a-f]*) continue ;;
            esac
            [ ${#name} -eq 40 ] || continue
            found=1
            if [ "$(readlink "$store/main" 2>/dev/null || true)" = "$name" ]; then
                echo "  $name (main)"
            else
                echo "  $name"
            fi
        done
        [ -n "$found" ] || echo "  (none)"
        if [ -d "$store/.staging/$revision" ]; then
            echo "$revision is staged by a gate but has not reached main"
        fi
    } >&2
    exit 1
fi

# Every listed file matches and no unlisted file exists.
(cd "$entry" && sha256sum --quiet --strict -c SHA256SUMS) >&2 ||
    die "checksum mismatch in $entry"
listed=$(wc -l <"$entry/SHA256SUMS")
present=$(cd "$entry" && find sdk -type f | wc -l)
[ "$listed" -eq "$present" ] || die "$entry has files missing from SHA256SUMS"

jq -se --arg rev "$revision" 'length==1 and (.[0] | .revision==$rev and .development==false)' \
    "$entry/sdk/sdk.json" >/dev/null || die "invalid SDK metadata for $revision"

while [ "${dest%/}" != "$dest" ]; do dest=${dest%/}; done
[ -n "$dest" ] || die 'invalid destination'
parent=$(dirname -- "$dest")
mkdir -p -- "$parent"
tmp=$(mktemp -d "$parent/.typeql-sdk-install.XXXXXX")
registry=
cleanup() {
    status=$?
    trap - EXIT
    trap '' HUP INT TERM
    if [ -n "$registry" ]; then rm -f -- "$registry" || :; fi
    if [ -e "$tmp/old" ] || [ -L "$tmp/old" ]; then
        if [ ! -e "$dest" ] && [ ! -L "$dest" ]; then
            mv -T -- "$tmp/old" "$dest" ||
                die "restore failed, previous installation preserved at $tmp/old"
        elif [ -e "$tmp/sdk" ]; then
            die "destination changed, previous installation preserved at $tmp/old"
        fi
    fi
    rm -rf -- "$tmp"
    exit "$status"
}
trap cleanup EXIT
trap 'exit 130' HUP INT TERM
cp -R -- "$entry/sdk" "$tmp/sdk"
chmod -R u+w -- "$tmp/sdk"

# Register before touching the destination. An interruption may leave a
# conservative pin, but never a successfully installed unregistered consumer.
if [ -n "$lock" ]; then
    abs=$(CDPATH= cd -- "$(dirname -- "$lock")" && pwd -P)/$(basename -- "$lock")
    case $abs in
        *'
'*) die 'lock path must fit on one line' ;;
    esac
    list=$store/consumers
    if [ -e "$list" ] || [ -L "$list" ]; then
        [ -f "$list" ] && [ -r "$list" ] && [ ! -L "$list" ] || die "invalid registry $list"
    fi
    if [ ! -f "$list" ] || ! grep -Fqx -- "$abs" "$list"; then
        registry=$(mktemp "$store/.consumers.XXXXXX")
        if [ -f "$list" ]; then
            # Keep a complete final line even when a manually edited file lacks LF.
            awk '1' < "$list" > "$registry"
        fi
        printf '%s\n' "$abs" >> "$registry"
        mv -T -- "$registry" "$list"
        registry=
    fi
fi
if [ -e "$dest" ] || [ -L "$dest" ]; then
    mv -T -- "$dest" "$tmp/old"
fi
mv -T -- "$tmp/sdk" "$dest"
echo "installed TypeQL $revision into $dest"
