# syntax=docker/dockerfile:1.7

FROM rust:1.96-alpine AS build

RUN apk add --no-cache build-base linux-headers musl-dev zlib=1.4-r0

WORKDIR /src
ARG TORRENTNG_CARGO_FEATURES=system-allocator
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN --mount=type=cache,id=torrentng-client-benchmark-cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=torrentng-client-benchmark-cargo-git,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,id=torrentng-client-benchmark-cargo-target,target=/src/target,sharing=locked \
    cargo build --release --locked --target x86_64-unknown-linux-musl -p torrentngd \
    --no-default-features --features "$TORRENTNG_CARGO_FEATURES" \
    && cp /src/target/x86_64-unknown-linux-musl/release/torrentngd /torrentngd

FROM node:22.23.4-bookworm-slim@sha256:de170b39439eb0e5a3444ad7d60b015614a381e10fecae2e30ec9e735122f38d AS webui-build

WORKDIR /webui
COPY webui/package.json webui/package-lock.json ./
RUN --mount=type=cache,id=torrentng-client-benchmark-npm,target=/root/.npm,sharing=locked npm ci
COPY webui/ ./
RUN TNG_WEBUI_OUT_DIR=dist npm run build

FROM alpine:3.24.4@sha256:f59abe656b692d901e184be3445e084786602108599d2a51d229c0f5a48c71bf
ARG TNG_UID=1000
ARG TNG_GID=1000
ARG TORRENTNG_SOURCE_REVISION=unknown
ARG TORRENTNG_SOURCE_FINGERPRINT=unknown
ARG TORRENTNG_CARGO_FEATURES=default

RUN apk add --no-cache ca-certificates curl jq tini util-linux zlib=1.4-r0 \
    && apk upgrade --no-cache busybox busybox-binsh ssl_client libcrypto3 libssl3 \
    && case "$TNG_UID" in ''|*[!0-9]*) echo "TNG_UID must be a nonzero numeric ID" >&2; exit 1;; *[1-9]*) :;; *) echo "TNG_UID must be a nonzero numeric ID" >&2; exit 1;; esac \
    && case "$TNG_GID" in ''|*[!0-9]*) echo "TNG_GID must be a nonzero numeric ID" >&2; exit 1;; *[1-9]*) :;; *) echo "TNG_GID must be a nonzero numeric ID" >&2; exit 1;; esac \
    && mkdir -p /data /downloads /config /var/lib/torrentngd /usr/share/torrentng/webui /run/secrets \
    && chown -R "$TNG_UID:$TNG_GID" /data /downloads /config /var/lib/torrentngd /run/secrets

COPY --from=build /torrentngd /usr/local/bin/torrentngd
COPY --from=webui-build /webui/dist /usr/share/torrentng/webui
COPY deploy/native/config.toml /etc/torrentngd/config.toml
COPY deploy/container/identity.sh /usr/local/lib/torrentng/identity.sh
COPY deploy/native/vpn-port-sync.sh /usr/local/lib/torrentng/vpn-port-sync.sh
COPY deploy/native/entrypoint.sh /entrypoint.sh
RUN chmod +x /entrypoint.sh /usr/local/lib/torrentng/vpn-port-sync.sh

ENV TNG_STATIC_DIR=/usr/share/torrentng/webui
ENV RUST_LOG=info
ENV TNG_DEFAULT_UID="${TNG_UID}"
ENV TNG_DEFAULT_GID="${TNG_GID}"

LABEL org.opencontainers.image.title="TorrentNG Engine" \
      org.opencontainers.image.description="TorrentNG Engine: native Rust BitTorrent client with the shared WebUI/API, migration tooling, storage, jobs, and recovery." \
      org.opencontainers.image.revision="${TORRENTNG_SOURCE_REVISION}" \
      org.torrentng.source.fingerprint="${TORRENTNG_SOURCE_FINGERPRINT}" \
      org.torrentng.cargo.features="${TORRENTNG_CARGO_FEATURES}"

# Root is used only to prepare configured PUID/PGID paths; identity.sh then
# drops the UID/GID and all capabilities before starting the daemon.
# nosemgrep: dockerfile.security.last-user-is-root.last-user-is-root -- identity.sh drops the UID/GID and capabilities before starting the daemon; trivy:ignore:DS-0002:exp:2027-01-25
USER root
VOLUME ["/data", "/downloads", "/var/lib/torrentngd", "/config"]
EXPOSE 8080 44444 44444/udp

ENTRYPOINT ["/entrypoint.sh"]
CMD []
