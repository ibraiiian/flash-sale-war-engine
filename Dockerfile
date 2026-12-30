FROM rust:1.100-slim-bookworm AS build

RUN apt-get update && apt-get install -y --no-install-recommends build-essential pkg-config

WORKDIR /src
COPY . .
RUN cargo build --release --locked

FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --create-home app

WORKDIR /srv/app
COPY --from=build /src/target/release/flash-sale-war-engine ./flash-sale-war-engine
COPY public ./public
COPY resources/views ./resources/views
COPY --chown=app storage ./storage

USER app
ENV SERVER_HOST=0.0.0.0 SERVER_PORT=8000
EXPOSE 8000
CMD ["./flash-sale-war-engine", "serve"]
