# rust-health — multi-stage Docker build
#
# Stage 1 builds the frontend (Node 24, the version the repo pins in CI).
# Stage 2 builds the Rust release binary (migrations are compiled in).
# Stage 3 is the slim runtime: the binary plus the directories it reads
# while running — public/ (with the built assets), resources/views/ and
# storage/ (see the Laravel Rust deployment guide).
#
# Build:  docker compose build
# Run:    docker compose up -d   (see the install guide in README.md)

# ---- Stage 1: frontend ----
FROM node:24-bookworm-slim AS frontend

WORKDIR /app

COPY package.json package-lock.json ./
RUN npm ci

COPY resources ./resources
COPY vite.config.ts tsconfig.json ./
COPY public ./public
RUN npm run build

# ---- Stage 2: Rust binary ----
FROM rust:1-bookworm AS builder

WORKDIR /app

COPY Cargo.toml Cargo.lock ./
# src/ must be present before `cargo fetch`: Cargo.toml declares
# [lib] name = "app", so cargo refuses to parse the manifest
# without src/lib.rs (found by the CI Docker smoke job).
COPY src ./src
COPY database ./database
COPY build.rs ./
COPY .cargo ./.cargo
RUN cargo fetch --locked
RUN cargo build --release --locked

# ---- Stage 3: runtime ----
FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*

# The server listens on every interface inside the container; nginx is
# the only service that can reach it (see docker-compose.yml).
ENV SERVER_HOST=0.0.0.0
ENV SERVER_PORT=8000

WORKDIR /app

RUN useradd --create-home --shell /usr/sbin/nologin app \
    && mkdir -p /app/storage

COPY --from=builder /app/target/release/rust-health ./rust-health
COPY --from=frontend /app/public ./public
COPY resources/views ./resources/views
COPY storage ./storage
COPY .env.example ./.env.example

RUN chown -R app:app /app
USER app

EXPOSE 8000

# No arguments: the binary serves the application.
CMD ["./rust-health"]
