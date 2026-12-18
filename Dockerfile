FROM oven/bun:1 AS web
WORKDIR /web
COPY apps/web/package.json apps/web/bun.lock ./
RUN bun install --frozen-lockfile
COPY apps/web ./
RUN bun run build

FROM rust:1.95-bookworm AS server
RUN apt-get update && apt-get install -y --no-install-recommends cmake libasound2-dev && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY .cargo .cargo
COPY crates crates
COPY prompts prompts
COPY calls/call.html calls/call.html
RUN cargo build --release --locked -p dj-server

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl ffmpeg libasound2 python3 \
 && rm -rf /var/lib/apt/lists/*
COPY --from=ghcr.io/astral-sh/uv:0.9 /uv /usr/local/bin/uv
COPY --from=rclone/rclone:1 /usr/local/bin/rclone /usr/local/bin/rclone
WORKDIR /app
COPY --from=server /src/target/release/dj-server /usr/local/bin/dj-server
COPY --from=web /web/dist apps/web/dist
COPY stems stems
COPY calls/line.py calls/line.py
COPY scripts/sync_drive.py scripts/docker-entrypoint.sh scripts/
# Songs, stems, analysis and downloaded models all live in the /data volume.
ENV DJ_HOST=0.0.0.0 DJ_PORT=7878 DJ_LIBRARY_DIR=/data/library DJ_DATA_DIR=/data/cache \
    UV_CACHE_DIR=/data/uv UV_PYTHON_INSTALL_DIR=/data/uv/python TORCH_HOME=/data/torch \
    UV_EXTRA_INDEX_URL=https://download.pytorch.org/whl/cpu
VOLUME /data
EXPOSE 7878
HEALTHCHECK --interval=15s --timeout=5s --start-period=30s CMD curl -fsS http://127.0.0.1:7878/api/health || exit 1
CMD ["sh", "scripts/docker-entrypoint.sh"]
