#!/bin/sh
# Install a TypeQL SDK package from the local revision-keyed store.
# Builds nothing; needs only sh, cp, mv and sha256sum.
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
lock=
case ${1-} in
--lock)
    [ $# -eq 3 ] || usage
    lock=$2
    dest=$3
    [ -f "$lock" ] || die "lock file not found: $lock"
    revision=$(sed -n 's/^[[:space:]]*"revision"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$lock" | head -n 1)
    [ -n "$revision" ] || die "no revision in $lock"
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

parent=$(dirname -- "$dest")
mkdir -p "$parent"
tmp=$(mktemp -d "$parent/.typeql-sdk-install.XXXXXX")
trap 'rm -rf "$tmp"' EXIT INT TERM
cp -R "$entry/sdk" "$tmp/sdk"
chmod -R u+w "$tmp/sdk"
if [ -e "$dest" ] || [ -L "$dest" ]; then
    mv "$dest" "$tmp/old"
fi
mv "$tmp/sdk" "$dest"

if [ -n "$lock" ]; then
    abs=$(CDPATH= cd -- "$(dirname -- "$lock")" && pwd -P)/$(basename -- "$lock")
    touch "$store/consumers"
    grep -Fqx -- "$abs" "$store/consumers" || echo "$abs" >>"$store/consumers"
fi
echo "installed TypeQL $revision into $dest"
