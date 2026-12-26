#!/usr/bin/env bash
# Build and check the typeql-server image for one SDK revision.
#
#   build.sh build --revision REV --base-image NAME@sha256:DIGEST [--tag NAME]
#   build.sh build --revision REV --host-runtime [--tag NAME]
#   build.sh check --revision REV --image REF
#   build.sh verify --revision REV       (offline package check only)
#
# REV is the full commit of a revision promoted to the local SDK store
# (TYPEQL_SDK_STORE, else $XDG_DATA_HOME/typeql/sdk, else
# ~/.local/share/typeql/sdk). A missing or damaged entry is an error: this
# script never builds the SDK. "build" makes one image per revision from a
# context holding that package and optionally the local runtime, then runs
# "check". This compares the image with the store entry, inspects its
# configuration for credentials, runs
# every release executable inside it, initializes a throwaway fixture and
# starts the server on it with the restrictions of the Helm chart. It
# publishes a snapshot, restarts the server and opens a verified release.
# Needs bash, docker, sha256sum, jq, sqlite3, curl, GNU find and the checkout
# for this revision. Pulls only the pinned base image and pushes nothing.
set -euo pipefail

here=$(cd -- "$(dirname -- "$0")" && pwd -P)
# Executables the image and the chart start. Every file in the package's bin/
# is a release executable (typeql-dev RELEASE_BINARIES) and is checked too.
required=(typeql typeql-check typeql-refresh-snowflake typeql-server typeql-refresh-sqlite typeql-data-tests-sqlite)
# Environment names that must never come from the image configuration.
credential='(TOKEN|SECRET|PASSW|PASSPHRASE|PRIVATE|CREDENTIAL|API_?KEY)'

die() {
    echo "typeql-server image: $*" >&2
    exit 1
}
note() {
    echo "check: $*" >&2
}
usage() {
    echo "usage: $0 build --revision REV --base-image NAME@sha256:DIGEST [--tag NAME]" >&2
    echo "       $0 build --revision REV --host-runtime [--tag NAME]" >&2
    echo "       $0 check --revision REV --image REF" >&2
    echo "       $0 verify --revision REV" >&2
    exit 2
}

store_root() {
    if [[ -n ${TYPEQL_SDK_STORE-} ]]; then
        printf '%s\n' "$TYPEQL_SDK_STORE"
    elif [[ -n ${XDG_DATA_HOME-} ]]; then
        printf '%s\n' "$XDG_DATA_HOME/typeql/sdk"
    else
        printf '%s\n' "${HOME:?set HOME or TYPEQL_SDK_STORE}/.local/share/typeql/sdk"
    fi
}

# Sets entry, digest, platform and binaries for $revision. Accepts only an
# intact promoted package stamped with this revision.
verify_entry() {
    local store listed present name
    store=$(store_root)
    entry=$store/$revision
    [[ -d $entry/sdk && -f $entry/SHA256SUMS ]] ||
        die "revision $revision is not in the SDK store $store; promote it there, never rebuild it"
    [[ -z $(cd "$entry" && find sdk ! -type f ! -type d) ]] ||
        die "$entry/sdk holds entries other than regular files and directories"
    (cd "$entry" && sha256sum --quiet --strict -c SHA256SUMS) >&2 ||
        die "checksum mismatch in $entry"
    listed=$(wc -l <"$entry/SHA256SUMS")
    present=$(cd "$entry" && find sdk -type f | wc -l)
    ((listed == present)) || die "$entry has files missing from SHA256SUMS"
    local sdk_platform
    sdk_platform=$(jq --stream -ser --arg rev "$revision" '
        . as $events | [fromstream(.[])] | select(length==1) | .[0] | objects |
        select([tostream] == $events) |
        select(.revision==$rev and .development==false) | .platform | strings |
        select(.=="linux-x86_64" or .=="linux-aarch64")
    ' "$entry/sdk/sdk.json") || die "invalid revision, development flag or platform in $entry/sdk/sdk.json"
    case $sdk_platform in
    linux-x86_64) platform=linux/amd64 ;;
    linux-aarch64) platform=linux/arm64 ;;
    *) die "the package in $entry is not built for Linux on x86_64 or aarch64" ;;
    esac
    for name in "${required[@]}"; do
        [[ -f $entry/sdk/bin/$name ]] || die "the package lacks bin/$name"
    done
    mapfile -t binaries < <(find "$entry/sdk/bin" -mindepth 1 -maxdepth 1 -type f -printf '%f\n' | sort)
    digest=$(sha256sum "$entry/sdk/checksums.json")
    digest=${digest%% *}
}

cmd_build() {
    local runtime
    [[ $base == scratch || $base =~ ^[^[:space:]@]+@sha256:[0-9a-f]{64}$ ]] ||
        die "--base-image must be pinned by digest: NAME@sha256:<64 hex digits>"
    verify_entry
    image=${tag:-typeql-server:$revision}
    if docker image inspect "$image" >/dev/null 2>&1; then
        die "$image already exists; an image is built once per revision. Check it with: $0 check --revision $revision --image $image"
    fi
    mkdir -p "$work/context/runtime"
    cp "$here/Dockerfile" "$entry/SHA256SUMS" "$work/context/"
    cp -R "$entry/sdk" "$work/context/sdk"
    runtime=$base
    if [[ $base == scratch ]]; then
        bash "$here/runtime.sh" "$work/context/sdk/bin" "$platform" "$work/context/runtime" \
            | tee "$work/runtime.sha256"
        runtime=$(sha256sum "$work/runtime.sha256")
        runtime=sha256:${runtime%% *}
    fi
    # Contents stay as in the store; the unprivileged user can read them.
    chmod -R u=rwX,go=rX "$work/context"
    DOCKER_BUILDKIT=1 docker build --network none --platform "$platform" \
        --build-arg "BASE_IMAGE=$base" \
        --build-arg "TYPEQL_RUNTIME=$runtime" \
        --build-arg "TYPEQL_SDK_REVISION=$revision" \
        --build-arg "TYPEQL_SDK_CHECKSUMS=$digest" \
        --tag "$image" "$work/context"
    check_image
    echo "next: docker tag $image REGISTRY/typeql-server:$revision && docker push REGISTRY/typeql-server:$revision"
    echo "      and set image.digest in the chart to the pushed digest"
}

inspect() {
    docker image inspect --format "$1" "$image"
}

# Runs a container with the restrictions the chart applies to the pod.
in_image() {
    docker run --rm --network none --read-only --tmpfs /tmp:rw,mode=1777 --user 65532:65532 --cap-drop ALL \
        --security-opt no-new-privileges --platform "$platform" "$@"
}

check_image() {
    local cid line name output
    docker image inspect "$image" >/dev/null 2>&1 ||
        die "image $image is not available locally; pull it first"

    [[ $(inspect '{{.Os}}/{{.Architecture}}') == "$platform" ]] || die "$image is not a $platform image"
    [[ $(inspect '{{index .Config.Labels "org.opencontainers.image.revision"}}') == "$revision" ]] ||
        die "$image is labelled with another SDK revision"
    [[ $(inspect '{{index .Config.Labels "typeql.sdk.checksums"}}') == "$digest" ]] ||
        die "$image is labelled with other SDK checksums"
    [[ $(inspect '{{.Config.User}}') == 65532:65532 ]] || die "$image must run as 65532:65532"
    [[ $(inspect '{{.Config.StopSignal}}') == SIGTERM ]] || die "$image must stop with SIGTERM"
    [[ $(inspect '{{json .Config.Entrypoint}}') == '["/opt/typeql/sdk/bin/typeql-server"]' ]] ||
        die "$image must start /opt/typeql/sdk/bin/typeql-server"
    while IFS= read -r line; do
        name=${line%%=*}
        if [[ $name =~ ^(TYPEQL_|SNOWFLAKE_) || ${name^^} =~ $credential ]]; then
            die "$image sets $name in its configuration; settings and secrets belong to the pod"
        fi
    done < <(inspect '{{range .Config.Env}}{{println .}}{{end}}')
    note "configuration names SDK $revision, runs as 65532 and carries no credentials"

    cid=$(docker create --platform "$platform" "$image")
    containers+=("$cid")
    docker cp "$cid:/opt/typeql/." "$work/opt"
    [[ $(cd "$work/opt" && LC_ALL=C ls -A | tr '\n' ' ') == 'SHA256SUMS sdk ' ]] ||
        die "/opt/typeql in $image holds unexpected files"
    cmp -s "$work/opt/SHA256SUMS" "$entry/SHA256SUMS" ||
        die "SHA256SUMS in $image differs from the store entry"
    (cd "$work/opt" && sha256sum --quiet --strict -c SHA256SUMS) >&2 ||
        die "/opt/typeql in $image does not match SHA256SUMS"
    (($(wc -l <"$work/opt/SHA256SUMS") == $(cd "$work/opt" && find sdk -type f | wc -l))) ||
        die "/opt/typeql in $image has files missing from SHA256SUMS"
    note "/opt/typeql equals the store entry"

    for name in "${binaries[@]}"; do
        output=$(in_image --entrypoint "/opt/typeql/sdk/bin/$name" "$image" --sdk-revision) ||
            die "bin/$name does not answer --sdk-revision in $image"
        [[ $output == "$revision" ]] || die "bin/$name reports revision '$output' instead of $revision"
        output=$(in_image --entrypoint "/opt/typeql/sdk/bin/$name" "$image" --sdk-checksums) ||
            die "bin/$name does not answer --sdk-checksums in $image"
        [[ $output == "$digest" ]] || die "bin/$name was built for other SDK checksums"
    done
    in_image "$image" --help >/dev/null || die "typeql-server --help fails in $image"
    note "every release executable (${binaries[*]}) loads in the base image and reports SDK $revision"

    bash "$here/smoke.sh" --image "$image" "$platform" "$entry/sdk/sdk.json"
    echo "typeql-server image: $image is SDK $revision for $platform and passed all checks"
}

action=${1-}
(($#)) && shift
revision='' base='' tag='' image=''
while (($#)); do
    if [[ $1 == --host-runtime ]]; then
        [[ -z $base ]] || usage
        base=scratch
        shift
        continue
    fi
    (($# >= 2)) || usage
    case $1 in
    --revision) revision=$2 ;;
    --base-image) [[ -z $base && $2 != scratch ]] || usage; base=$2 ;;
    --tag) tag=$2 ;;
    --image) image=$2 ;;
    *) usage ;;
    esac
    shift 2
done
[[ $action == build || $action == check || $action == verify ]] || usage
[[ $revision =~ ^[0-9a-f]{40}$ ]] || die "--revision must be a full 40-character lowercase commit id"
if [[ $action == verify ]]; then
    [[ -z $base && -z $image && -z $tag ]] || usage
    verify_entry
    printf '%s\n' "$platform"
    exit 0
fi
for tool in docker sha256sum sqlite3 curl jq; do
    command -v "$tool" >/dev/null || die "$tool is required"
done

work=$(mktemp -d "${TMPDIR:-/tmp}/tq-image.XXXXXX")
containers=()
cleanup() {
    if ((${#containers[@]})); then
        docker rm --force "${containers[@]}" >/dev/null 2>&1 || true
    fi
    rm -rf -- "$work"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

case $action in
build)
    [[ -n $base && -z $image ]] || usage
    cmd_build
    ;;
check)
    [[ -n $image && -z $base && -z $tag ]] || usage
    verify_entry
    check_image
    ;;
esac
