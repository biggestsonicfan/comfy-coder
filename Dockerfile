# comfy-bot's Coder module: one process, no data of its own. A rental runs the
# static binary of the release instead; this image is for any machine with
# docker and an Ollama.
#   docker run --rm --network host -e OLLAMA_URL=http://localhost:11434 ghcr.io/biggestsonicfan/comfy-coder
ARG RUST_REF=1.100
FROM rust:${RUST_REF}-slim-trixie AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
# the card and the two pages are built into the binary
COPY persona ./persona
COPY pages ./pages
RUN cargo build --release --locked

FROM debian:trixie-slim
ENV DEBIAN_FRONTEND=noninteractive
# curl: the health check.
RUN apt-get update && apt-get install -y --no-install-recommends curl \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/comfy-coder /usr/local/bin/comfy-coder
ENV CODER_LISTEN=0.0.0.0:8091 \
    OLLAMA_URL=http://localhost:11434 \
    CODER_LIBRARY=/data/coder-library
USER nobody
EXPOSE 8091
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
  CMD curl -fsS http://127.0.0.1:8091/health || exit 1
STOPSIGNAL SIGTERM
CMD ["comfy-coder"]
