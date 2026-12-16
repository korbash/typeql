# TypeQL Server image for exactly one SDK revision.
#
# Build it only with deploy/image/build.sh. The script verifies the SDK store
# entry, stages the package and optional local Linux runtime, then checks the
# result. No consumer project, credentials or environment files enter the
# image: connection settings and secrets reach the pod at run time.
ARG BASE_IMAGE=scratch
FROM ${BASE_IMAGE}

ARG TYPEQL_SDK_REVISION
ARG TYPEQL_SDK_CHECKSUMS
ARG TYPEQL_RUNTIME
LABEL org.opencontainers.image.title="typeql-server" \
      org.opencontainers.image.revision="${TYPEQL_SDK_REVISION}" \
      typeql.runtime="${TYPEQL_RUNTIME}" \
      typeql.sdk.checksums="${TYPEQL_SDK_CHECKSUMS}"

# Empty for a pinned base. Only the loader and selected libraries for scratch.
COPY runtime/ /
COPY SHA256SUMS /opt/typeql/SHA256SUMS
COPY sdk /opt/typeql/sdk

USER 65532:65532
# typeql-server stops cleanly on SIGTERM and SIGINT. Explicit, so that a base
# image cannot substitute a signal the server does not handle.
STOPSIGNAL SIGTERM
ENTRYPOINT ["/opt/typeql/sdk/bin/typeql-server"]
CMD ["--config", "/etc/typeql-server/config/config.json"]
