# The static binaries, with their SHA-256 checksums, in dist/linux_amd64 and dist/linux_arm64:
#   docker buildx build --platform linux/amd64,linux/arm64 --target binary --output dist .
# The image, for this machine (add --platform as above, and --push, for both):
#   docker buildx build --tag ghcr.io/driquet/delire --load .

FROM --platform=$BUILDPLATFORM tonistiigi/xx:1.10.0 AS xx

# Runs on the builder's own architecture and cross-compiles, C code (SQLite, AWS-LC) included.
FROM --platform=$BUILDPLATFORM rust:1.100-alpine3.25 AS build
RUN apk add --no-cache clang file lld
COPY --from=xx / /
WORKDIR /src
# Dependencies are downloaded once for both targets, and again only when these files change.
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && touch src/lib.rs && cargo fetch --locked
ARG TARGETPLATFORM
ARG TARGETARCH
RUN xx-apk add --no-cache gcc musl-dev && xx-cargo --setup-target-triple
COPY . .
# The touch makes cargo see files added to migrations/, assets/ or locales/, which it does not
# track, when target/ comes from the cache. /data is for the image below, which cannot mkdir.
RUN --mount=type=cache,id=delire-target-$TARGETARCH,target=/src/target \
    touch src/lib.rs \
    && xx-cargo build --release --locked --offline \
    && mkdir /out /data \
    && cp "target/$(xx-cargo --print-target-triple)/release/delire" "/out/delire-linux-$TARGETARCH" \
    && cd /out \
    && xx-verify --static "delire-linux-$TARGETARCH" \
    && sha256sum "delire-linux-$TARGETARCH" > "delire-linux-$TARGETARCH.sha256"

FROM scratch AS binary
COPY --from=build /out /

# Brings what the binary reads at run time: CA certificates, timezone data, and a /var/tmp for
# SQLite's temporary files. Runs as user 65532.
FROM gcr.io/distroless/static-debian13:nonroot
ARG TARGETARCH
# Links the image to the repository on GitHub.
LABEL org.opencontainers.image.source=https://github.com/driquet/delire
# In the image's environment, so that `docker exec … delire backup` and the like have them too.
ENV DELIRE_LISTEN=0.0.0.0:8080 DELIRE_DATA_DIR=/data
COPY --from=build /out/delire-linux-$TARGETARCH /usr/local/bin/delire
# A new named volume takes its owner from this directory.
COPY --from=build --chown=65532:65532 /data /data
VOLUME /data
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/delire"]
CMD ["serve"]
