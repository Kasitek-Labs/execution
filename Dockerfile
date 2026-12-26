FROM rust:1.91-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --release -p kasitek-execution-server

FROM debian:bookworm-slim
ARG EXECUTION_VERSION=""
ARG SOURCE_COMMIT=""
RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates curl \
  && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/kasitek-execution-server /usr/local/bin/kasitek-execution-server
LABEL org.opencontainers.image.source="https://github.com/Kasitek-Labs/execution" \
      org.opencontainers.image.licenses="Apache-2.0" \
      org.opencontainers.image.description="Durable execution engine server by KasiTek Labs" \
      org.opencontainers.image.version="${EXECUTION_VERSION}" \
      org.opencontainers.image.revision="${SOURCE_COMMIT}"
ENV ENGINE_ADDR=0.0.0.0:8080
EXPOSE 8080
CMD ["kasitek-execution-server"]
