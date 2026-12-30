#!/usr/bin/env bash
# Bare-metal Ubuntu/Debian production installer for Irboard Rust:
#   Backend:    Laravel Rust (irboard-rust release binary)
#   Database:   SQLite (WAL mode)
#   Cache:      Redis (DB 1)
#   Session:    Redis (DB 2)
#   Queue:      Redis (DB 3 + systemd queue:work)
#   Web Server: Nginx reverse proxy
set -euo pipefail

APP_DIR="${APP_DIR:-/opt/irboard}"
DOMAIN="${DOMAIN:-panel.example.com}"
SRC_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

if [[ "${EUID}" -ne 0 ]]; then
    echo "Run as root (e.g. sudo DOMAIN=panel.yourdomain.com bash scripts/setup_production.sh)" >&2
    exit 1
fi

echo "==> [1/7] Installing system packages (nginx, redis-server, curl, ca-certificates)"
apt-get update
apt-get install -y --no-install-recommends nginx redis-server curl ca-certificates

echo "==> [2/7] Creating system user & directories in ${APP_DIR}"
id -u irboard >/dev/null 2>&1 || useradd --system --home "${APP_DIR}" --shell /usr/sbin/nologin irboard
install -d -o irboard -g irboard "${APP_DIR}" "${APP_DIR}/database" "${APP_DIR}/storage/app" "${APP_DIR}/storage/logs"

echo "==> [3/7] Copying release binary, Vite bundle, schema, and rules"
if [[ ! -x "${SRC_DIR}/target/release/irboard-rust" ]]; then
    echo "Error: build the release binary first with 'cargo build --release --locked' and 'npm run build'." >&2
    exit 1
fi
install -m 0755 -o irboard -g irboard "${SRC_DIR}/target/release/irboard-rust" "${APP_DIR}/irboard-rust"
rm -rf "${APP_DIR}/public" "${APP_DIR}/resources" "${APP_DIR}/database/schema"
cp -a "${SRC_DIR}/public" "${APP_DIR}/public"
install -d -o irboard -g irboard "${APP_DIR}/resources"
cp -a "${SRC_DIR}/resources/rules" "${APP_DIR}/resources/rules"
cp -a "${SRC_DIR}/resources/views" "${APP_DIR}/resources/views"
cp -a "${SRC_DIR}/database/schema" "${APP_DIR}/database/schema"

if [[ ! -f "${APP_DIR}/.env" ]]; then
    cp "${SRC_DIR}/.env.production.example" "${APP_DIR}/.env"
    sed -i "s|https://panel.example.com|https://${DOMAIN}|g" "${APP_DIR}/.env"
    chmod 600 "${APP_DIR}/.env"
fi
chown -R irboard:irboard "${APP_DIR}"

echo "==> [4/7] Generating APP_KEY (if empty) & running SQLite migrations"
if grep -q '^APP_KEY=$' "${APP_DIR}/.env"; then
    su -s /bin/sh irboard -c "cd '${APP_DIR}' && ./irboard-rust key:generate"
fi
su -s /bin/sh irboard -c "cd '${APP_DIR}' && ./irboard-rust migrate --force"

echo "==> [5/7] Configuring Redis (AOF persistence + noeviction for Queue/Session safety)"
install -d /etc/redis/redis.conf.d
cp "${SRC_DIR}/deploy/redis/redis-irboard.conf" /etc/redis/redis.conf.d/irboard.conf
if ! grep -q 'include /etc/redis/redis.conf.d/\*.conf' /etc/redis/redis.conf 2>/dev/null; then
    echo 'include /etc/redis/redis.conf.d/*.conf' >> /etc/redis/redis.conf
fi
systemctl enable redis-server
systemctl restart redis-server
redis-cli ping

echo "==> [6/7] Installing systemd units (web, Redis queue worker, scheduler)"
for unit in irboard-web.service irboard-queue.service irboard-schedule.service; do
    sed "s|/opt/irboard|${APP_DIR}|g" "${SRC_DIR}/deploy/systemd/${unit}" > "/etc/systemd/system/${unit}"
done
systemctl daemon-reload
systemctl enable irboard-web irboard-queue irboard-schedule
systemctl restart irboard-web irboard-queue irboard-schedule

echo "==> [7/7] Installing Nginx site config for ${DOMAIN}"
sed -e "s|panel.example.com|${DOMAIN}|g" -e "s|/opt/irboard|${APP_DIR}|g" \
    "${SRC_DIR}/deploy/nginx/irboard.conf" > /etc/nginx/sites-available/irboard
ln -sf /etc/nginx/sites-available/irboard /etc/nginx/sites-enabled/irboard
rm -f /etc/nginx/sites-enabled/default
echo "Note: ensure TLS certs exist at /etc/letsencrypt/live/${DOMAIN}/ (e.g. via certbot --nginx -d ${DOMAIN}) before reloading Nginx."
echo "Setup complete! Check status with:"
echo "  systemctl status irboard-web irboard-queue irboard-schedule redis-server nginx"
echo "  curl -fsS http://127.0.0.1:8000/up"
