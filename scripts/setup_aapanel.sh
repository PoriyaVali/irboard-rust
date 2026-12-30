#!/usr/bin/env bash
# Fresh single-site installation from a trusted, separate checkout.
set -euo pipefail

die() { echo "Irboard: $*" >&2; exit 1; }

configure() {
    domain=$1
    local label='[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?'
    [[ ${#domain} -le 253 && $domain =~ ^$label(\.$label)+$ ]] || die "Invalid domain"
    site=/www/wwwroot/$domain
    panel=/www/server/panel/vhost/nginx
    extension=$panel/extension/$domain/irboard-rust.conf
    node_root=/www/server/nodejs
    nginx=/www/server/nginx/sbin/nginx
    units=/etc/systemd/system
    home=/home/irboard
    services=(irboard-web irboard-queue irboard-schedule)
    src=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)
}

check_site() {
    local conf=$panel/$domain.conf
    [[ -d $site && ! -L $site && -f $conf ]] || die "Create the aaPanel site first"
    awk -v root="$site/public;" -v ext="${extension%/*}/*.conf;" '
        $1=="root" && $2==root { found=1 }
        $1=="include" && $2==ext { included=1 }
        $1=="ssl_certificate" { tls=1 }
        END {exit !(found && included && tls)}
    ' "$conf" || die "Check /public, HTTPS and the aaPanel extension include"
    "$nginx" -t
    redis_cli=$(command -v redis-cli || echo /www/server/redis/src/redis-cli)
    [[ $("$redis_cli" -h 127.0.0.1 -p 6379 ping) == PONG &&
       $("$redis_cli" -h 127.0.0.1 -p 6379 select 3) == OK ]] ||
        die "Expected local Redis with databases 0–3"
}

check_fresh() {
    local service
    for service in "${services[@]}"; do
        [[ ! -e $units/$service.service && ! -L $units/$service.service ]] ||
            die "Existing service: $service"
    done
    [[ ! -e $extension && ! -L $extension ]] || die "Existing proxy configuration"
    [[ ! -L $site/public && -z $(find "$site" -mindepth 1 -maxdepth 1 \
        ! -name public ! -name .well-known ! -name .user.ini -print -quit) ]] ||
        die "Site contains files. Use --check for an existing installation."
    if [[ -e $site/public ]]; then
        [[ -d $site/public && -z $(find "$site/public" -mindepth 1 -print -quit) ]] ||
            die "Expected an empty public directory"
    fi
    local listeners
    listeners=$(ss -H -lnt 'sport = :8000')
    [[ -z $listeners ]] || die "Port 8000 is occupied"
}

render_unit() {
    sed -e 's/ redis-server\.service//g' \
        -e "s|/opt/irboard/irboard-rust|$site/target/release/irboard-rust|g" \
        -e "s|/opt/irboard|$site|g" -e 's/--concurrency 4/--concurrency 2/' \
        -e '/^\[Service\]/a UMask=0077' "$src/deploy/systemd/$1.service"
}

as_app() {
    runuser -u irboard -- env -i HOME="$home" USER=irboard LANG=C.UTF-8 \
        PATH="$home/.cargo/bin:$nodebin:/usr/local/bin:/usr/bin:/bin" \
        npm_config_cache="$home/.npm" "$@"
}

build() {
    local node rev
    nodebin=
    while read -r node; do
        [[ -x $node ]] || continue
        nodebin=${node%/*}
        if as_app "$node" -e '
          const [m,n] = process.versions.node.split(".").map(Number)
          process.exit(+!(m>=26 || m===24 && n>=11 || m===22 && n>=18))
        ' && as_app npm --version; then break; fi
        nodebin=
    done < <(printf '%s\n' "$node_root"/v*/bin/node | sort -Vr)
    [[ -n $nodebin ]] || die "Install a compatible Node.js version in aaPanel"
    if [[ ! -x $home/.cargo/bin/cargo ]]; then
        curl --proto '=https' --tlsv1.2 -fsS https://sh.rustup.rs |
            as_app sh -s -- -y --profile minimal --no-modify-path
    fi
    rev=$(git -C "$src" rev-parse --verify HEAD)
    [[ $rev =~ ^[0-9a-f]{40}$ ]] || die "Invalid source revision"
    # Keep partial builds outside the vhost. A failed build leaves the site empty.
    local stage
    stage=$(as_app mktemp -d "$home/build.XXXXXXXX")
    git -C "$src" archive "$rev" | as_app tar -x -C "$stage"
    cd "$stage"
    as_app npm ci
    as_app npm run build
    as_app test -s public/build/manifest.json
    as_app cargo build --release --locked -j 1
    check_fresh
    as_app mkdir -p "$site/target/release" "$site/database" "$site/storage/logs" "$site/resources"
    as_app cp -a public "$site/"
    if [[ -d storage ]]; then
        as_app cp -a storage/. "$site/storage/"
    fi
    as_app mkdir -p "$site/storage/logs"
    if [[ -d resources/rules ]]; then
        as_app cp -a resources/rules "$site/resources/"
    fi
    if [[ -d resources/views ]]; then
        as_app cp -a resources/views "$site/resources/"
    fi
    if [[ -d database/schema ]]; then
        as_app cp -a database/schema "$site/database/"
    fi
    as_app install -m 0755 target/release/irboard-rust "$site/target/release/"
    # Record installed commit SHA so scripts/update_aapanel.sh can update artifact installs seamlessly.
    printf '%s\n' "$rev" | as_app bash -c 'umask 022; cat > "$1"' _ "$site/.irboard-revision"
    as_app chmod 0644 "$site/.irboard-revision"
    cd "$site"
    [[ $stage == "$home"/build.???????? ]] || die "Unexpected build path"
    as_app rm -rf -- "$stage"
}

initialize() {
    local bin=./target/release/irboard-rust
    as_app chmod 700 database
    sed "s|^APP_URL=.*|APP_URL=https://$domain|" "$src/.env.production.example" |
        as_app bash -c 'umask 077; set -C; cat > .env'
    as_app "$bin" key:generate
    as_app chmod 600 .env
    as_app "$bin" migrate --force
    as_app chmod 600 database/irboard.sqlite
    as_app "$bin" irboard:status
}

probe() {
    local code
    code=$(curl -sS --noproxy '*' -o /dev/null --max-time 5 -w '%{http_code}' "$@") || return 1
    [[ $code == 200 ]]
}

health() {
    local service
    for service in "${services[@]}"; do
        systemctl is-active --quiet "$service" || return 1
    done
    probe -H "Host: $domain" -H 'X-Forwarded-Proto: https' http://127.0.0.1:8000/up || return 1
    probe --resolve "$domain:443:127.0.0.1" "https://$domain/up" || return 1
    probe --resolve "$domain:443:127.0.0.1" "https://$domain/" || return 1
    probe --resolve "$domain:443:127.0.0.1" "https://$domain/build/manifest.json"
}

publish() {
    mkdir -p "${extension%/*}"
    (set -C; cat "$src/deploy/nginx/aapanel.conf" > "$extension")
    if "$nginx" -t && "$nginx" -s reload; then
        for _ in {1..10}; do
            if health; then return 0; fi
            sleep 1
        done
    fi
    rm -- "$extension"
    "$nginx" -t && "$nginx" -s reload
    die "Proxy validation failed. Removed the new extension. Check systemd logs and TLS."
}

main() {
    [[ $# == 2 && ($1 == --install || $1 == --check) ]] ||
        die "Usage: bash scripts/setup_aapanel.sh --install|--check panel.example.com"
    configure "$2"
    [[ $EUID == 0 ]] || die "Run as root"
    export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
    cd /
    umask 022
    check_site
    if [[ $1 == --check ]]; then
        health || die "Check services, loopback HTTP and local HTTPS"
        echo "Services, local HTTP, HTTPS and manifest OK"
        return
    fi

    exec 9>/run/irboard-install.lock
    flock -n 9 || die "Another installation is running"
    check_fresh
    git -C "$src" rev-parse --verify HEAD
    apt-get update
    apt-get install -y --no-install-recommends build-essential pkg-config curl \
        libssl-dev libsqlite3-dev ca-certificates cmake
    if ! id -u irboard >/dev/null 2>&1; then
        useradd --system --user-group --create-home --home-dir "$home" --shell /usr/sbin/nologin irboard
    fi
    [[ $(id -u irboard) != 0 && $(getent passwd irboard | cut -d: -f6) == "$home" ]] ||
        die "Unexpected irboard account"
    check_fresh
    install -d -m 0755 -o irboard -g irboard "$site" "$site/public"
    build
    initialize
    local service
    for service in "${services[@]}"; do
        (set -C; render_unit "$service" > "$units/$service.service")
    done
    systemctl daemon-reload
    systemctl enable --now "${services[@]}"
    publish
    echo "Ready: https://$domain/register — grant admin access explicitly after registration."
}

if [[ ${BASH_SOURCE[0]} == "$0" ]]; then main "$@"; fi
