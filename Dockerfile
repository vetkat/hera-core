# The images of Hera: the core `hera` and the reference plugin `hera-plugin-ping`.
#
#   docker build --target hera -t hera .
#   docker build --target hera-plugin-ping -t hera-plugin-ping .
#
# docs/designs/deployment.md has the design. Renovate raises the versions and the digests.

FROM rust:1.101-trixie@sha256:5acc77a1b13f4770295cabb9bec92ad15fea1f773af2e468a26af954b2fb31be AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p hera-core -p hera-plugin-ping \
    && mkdir /data

# The `cc` variant has glibc, libgcc and the CA certificates. SQLite is part of the binary.
FROM gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd AS hera
LABEL org.opencontainers.image.source="https://github.com/vetkat/hera-core"
LABEL org.opencontainers.image.description="Hera, a bot for Matrix: the core daemon"
# The directory belongs to the user of the image, so a new volume at /data is writable.
COPY --from=build --chown=65532:65532 /data /data
COPY --from=build /src/target/release/hera /usr/local/bin/hera
ENV HERA_LISTEN_ADDR=0.0.0.0:7878 \
    HERA_STORE_DIR=/data/store \
    HERA_PROPERTY_DB=/data/properties.db
VOLUME /data
EXPOSE 7878
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/hera"]

FROM gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd AS hera-plugin-ping
LABEL org.opencontainers.image.source="https://github.com/vetkat/hera-core"
LABEL org.opencontainers.image.description="Hera, a bot for Matrix: the reference plugin ping"
COPY --from=build /src/target/release/hera-plugin-ping /usr/local/bin/hera-plugin-ping
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/hera-plugin-ping"]
