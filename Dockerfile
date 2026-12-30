# Stage 1: Build React 19 + Inertia + Tailwind v4 frontend bundle
FROM node:22-bookworm-slim AS frontend
WORKDIR /app
COPY .npmrc package.json package-lock.json ./
RUN npm ci
COPY resources ./resources
COPY public ./public
COPY tsconfig.json vite.config.* ./
RUN npm run build

# Stage 2: Build release Rust binary (Laravel Rust + SQLite + Redis)
FROM rust:1.99-bookworm AS backend
WORKDIR /app
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libssl-dev ca-certificates && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock build.rs ./
COPY src ./src
COPY database ./database
COPY resources ./resources
RUN cargo build --release --locked

# Stage 3: Minimal production runtime image
FROM debian:bookworm-slim AS runtime
WORKDIR /app
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl tzdata \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --home /app --shell /usr/sbin/nologin irboard \
    && mkdir -p /app/database /app/storage/app /app/storage/logs /app/public /app/resources \
    && chown -R irboard:irboard /app

COPY --from=backend /app/target/release/irboard-rust /app/irboard-rust
COPY --from=frontend /app/public /app/public
COPY --from=backend /app/resources/rules /app/resources/rules
COPY --from=backend /app/resources/views /app/resources/views
COPY --from=backend /app/database/schema /app/database/schema

RUN chown -R irboard:irboard /app

USER irboard
ENV APP_ENV=production \
    SERVER_HOST=0.0.0.0 \
    SERVER_PORT=8000 \
    LOG_CHANNEL=stderr,daily \
    LOG_LEVEL=info,laravel::request=debug \
    LOG_FORMAT=json \
    LOG_DAILY_DAYS=14 \
    DB_CONNECTION=sqlite \
    DATABASE_URL=sqlite://database/irboard.sqlite?mode=rwc \
    CACHE_STORE=redis \
    SESSION_DRIVER=redis \
    SESSION_CONNECTION=session \
    QUEUE_CONNECTION=redis \
    REDIS_QUEUE_CONNECTION=queue

EXPOSE 8000
HEALTHCHECK --interval=15s --timeout=5s --start-period=10s --retries=3 \
    CMD curl -fsS http://127.0.0.1:8000/up >/dev/null || exit 1

ENTRYPOINT ["/app/irboard-rust"]
CMD ["serve"]

# Stage 4: Production Nginx reverse proxy with baked-in static assets
FROM nginx:1.27-alpine AS nginx
RUN rm -f /etc/nginx/conf.d/default.conf
COPY deploy/nginx/irboard-docker.conf /etc/nginx/conf.d/default.conf
COPY --from=frontend /app/public /var/www/irboard/public
