#!/usr/bin/env bash
# Offline tests. All paths and service operations are local fixtures.
set -euo pipefail
cd "$(dirname "$0")/.."
# shellcheck source=scripts/setup_aapanel.sh
source scripts/setup_aapanel.sh
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
reject() {
    if ("$@") 2>/dev/null; then die "Unexpected success: $*"; fi
}

reject configure '../etc/passwd'
reject configure 'a.b;id'
reject configure 'example..com'
configure panel.example.org
for service in "${services[@]}"; do
    render_unit "$service" > "$tmp/$service"
    grep -Fq "ExecStart=$site/target/release/irboard-rust " "$tmp/$service"
    grep -Fxq "ReadWritePaths=$site/database $site/storage" "$tmp/$service"
    if grep -Eq '/opt/irboard|redis-server.service' "$tmp/$service"; then exit 1; fi
done

site=$tmp/site
units=$tmp/units
panel=$tmp/nginx
extension=$panel/extension/$domain/irboard-rust.conf
nginx=fake_nginx
mkdir -p "$site/public" "$units" "$panel"
ss() { echo -n "${busy:-}"; }
redis-cli() { if [[ ${!#} == ping ]]; then echo PONG; else echo OK; fi; }
fake_nginx() { [[ ! -e $extension || ${invalid:-0} == 0 ]]; }
printf 'root %s/public;\ninclude %s/*.conf;\nssl_certificate test;\n' \
    "$site" "${extension%/*}" > "$panel/$domain.conf"
check_site
sed -i 's|/public;|;|' "$panel/$domain.conf"
reject check_site
check_fresh
busy=yes reject check_fresh
touch "$site/.env"
reject check_fresh
rm "$site/.env"
touch "$units/irboard-queue.service"
reject check_fresh
rm "$units/irboard-queue.service"

as_app() { "$@"; }
expected_rev=$(git -C "$src" rev-parse --verify HEAD)
(
    home=$tmp/home
    node_root=$tmp/node
    mkdir -p "$node_root/v26/bin" "$home/.cargo/bin"
    ln -s /bin/true "$node_root/v26/bin/node"
    ln -s /bin/true "$home/.cargo/bin/cargo"
    # Called indirectly by as_app.
    # shellcheck disable=SC2317
    npm() {
        if [[ $1 == run ]]; then
            mkdir -p public/build
            echo '{}' > public/build/manifest.json
        fi
    }
    # Called indirectly by as_app.
    # shellcheck disable=SC2317
    cargo() {
        [[ $* == 'build --release --locked -j 1' ]]
        mkdir -p target/release
        cp /bin/true target/release/irboard-rust
    }
    build
    [[ $PWD == "$site" && -x target/release/irboard-rust && -s public/build/manifest.json ]]
    [[ -d storage/logs && -d resources/rules && ! -d .git ]]
    [[ -f .irboard-revision && $(cat .irboard-revision) == "$expected_rev" ]]
    [[ $(stat -c %a .irboard-revision) == 644 ]]
    cat > target/release/irboard-rust <<'BIN'
#!/bin/sh
case "$*" in
  key:generate) echo generated >> .env ;;
  'migrate --force') touch database/irboard.sqlite ;;
  irboard:status) test -f database/irboard.sqlite ;;
  *) exit 1 ;;
esac
BIN
    chmod +x target/release/irboard-rust
    initialize
    grep -Fxq "APP_URL=https://$domain" .env
    [[ $(stat -c %a .env) == 600 && $(stat -c %a database/irboard.sqlite) == 600 ]]
)
health() { [[ ${unhealthy:-0} == 0 ]]; }
sleep() { :; }
invalid=1 reject publish
[[ ! -e $extension ]]
unhealthy=1 reject publish
[[ ! -e $extension ]]
publish
cmp "$src/deploy/nginx/aapanel.conf" "$extension"
echo "aaPanel installer tests passed"
