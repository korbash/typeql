#!/usr/bin/env bash
# Stage just the allowed ELF dependencies for a local SQLite image.
# No package rebuild, ldd, installed configuration, host environment or
# arbitrary library paths. Fail on any new dependency pending review.
set -euo pipefail
export LC_ALL=C

die() { echo "typeql-server runtime: $*" >&2; exit 1; }
[[ $# == 3 ]] || die "expected SDK_BIN PLATFORM EMPTY_RUNTIME_DIRECTORY"
bin=$1 platform=$2 root=$3
[[ -d $root && -z $(ls -A "$root") ]] || die "need an empty runtime directory"
case "$platform/$(uname -sm)" in
    "linux/amd64/Linux x86_64") loader=/lib64/ld-linux-x86-64.so.2; arch=x86_64 ;;
    "linux/arm64/Linux aarch64") loader=/lib/ld-linux-aarch64.so.1; arch=aarch64 ;;
    *) die "use a Linux glibc host of the SDK's architecture" ;;
esac
# Keep the loader at PT_INTERP and shared objects in its standard path.
dirs=(/usr/lib/"$arch"-linux-gnu /usr/lib /usr/lib64 /lib/"$arch"-linux-gnu /lib /lib64)
mkdir -p "$root/usr/lib" "$root${loader%/*}"
files=("$bin"/*)
for file in "${files[@]}"; do
    interp=$(readelf -Wl "$file" | sed -n 's/.*Requesting program interpreter: \([^]]*\)\].*/\1/p')
    [[ $interp == "$loader" ]] || die "unexpected interpreter for ${file##*/}"
done

stage() {
    local src=$1 dest=$2 real soname
    real=$(realpath -e "$src")
    case $real in
        /lib/*|/lib64/*|/usr/lib/*|/usr/lib64/*) ;;
        *) die "refusing library outside the system directories: $src" ;;
    esac
    soname=$(readelf -Wd "$real" | sed -n 's/.*(SONAME).*\[\([^]]*\)\].*/\1/p')
    [[ $soname == "${dest##*/}" ]] || die "unexpected SONAME for $src"
    install -m 0755 "$real" "$root$dest"
    files+=("$root$dest")
}

stage "$loader" "$loader"
for ((i=0; i<${#files[@]}; i++)); do
    needed=$(readelf -Wd "${files[i]}" | sed -n 's/.*(NEEDED).*\[\([^]]*\)\].*/\1/p')
    while read -r name; do
        case $name in
            ""|"${loader##*/}") continue ;;
            libc.so.6|libm.so.6|libgcc_s.so.1|libssl.so.[34]|libcrypto.so.[34]|\
            libz.so.1|libzstd.so.1|libbrotlienc.so.1|libbrotlidec.so.1|libbrotlicommon.so.1) ;;
            *) die "unsupported system dependency $name. Use --base-image instead" ;;
        esac
        [[ ! -f $root/usr/lib/$name ]] || continue
        for dir in "${dirs[@]}"; do
            if [[ -f $dir/$name ]]; then
                stage "$dir/$name" "/usr/lib/$name"
                break
            fi
        done
        [[ -f $root/usr/lib/$name ]] || die "missing system dependency $name"
    done <<< "$needed"
done
# The build log identifies every byte copied from the local system.
(cd "$root" && find . -type f -print0 | sort -z | xargs -0 sha256sum)
