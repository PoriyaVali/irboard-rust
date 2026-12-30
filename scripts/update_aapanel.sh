#!/usr/bin/env bash
# Run a reviewed, root-owned copy outside the application's writable tree.
set -euo pipefail

die() { echo "Irboard: $*" >&2; exit 1; }

configure() {
    domain=$1
    local label='[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?'
    [[ ${#domain} -le 253 && $domain =~ ^$label(\.$label)+$ ]] || die "Invalid domain"
    site=/www/wwwroot/$domain
    home=/home/irboard
    node_root=/www/server/nodejs
    backups=/root/irboard-backups
    repo=https://github.com/PoriyaVali/irboard-rust.git
    services=(irboard-web irboard-queue irboard-schedule)
    bin=target/release/irboard-rust
    db=database/irboard.sqlite
    nodebin=/usr/bin
    phase=online
    stage=
    backup=
}

app() {
    runuser -u irboard -- env -i HOME="$home" USER=irboard LANG=C.UTF-8 \
        PATH="$home/.cargo/bin:$nodebin:/usr/local/bin:/usr/bin:/bin" \
        npm_config_cache="$home/.npm" CARGO_TARGET_DIR="$home/update-target" \
        GIT_TERMINAL_PROMPT=0 "$@"
}

clean_checkout() {
    local changes
    [[ $(app git branch --show-current) == main ]] || die "Expected main"
    changes=$(app git status --porcelain --untracked-files=normal)
    [[ -z $changes ]] || die "Pending local changes. Review git status before updating."
}

preflight() {
    local service
    [[ -d $site/.git && ! -L $site && ! -L $site/.git ]] || die "Expected a Git checkout at $site"
    cd "$site"
    [[ -s .env && -s $db && -x $bin && -s public/build/manifest.json ]] || die "Incomplete installation"
    app grep -Fxq "APP_URL=https://$domain" .env || die "APP_URL mismatch"
    app grep -Fxq 'DATABASE_URL=sqlite://database/irboard.sqlite?mode=rwc' .env ||
        die "Expected the default SQLite database"
    for service in "${services[@]}"; do
        [[ $(systemctl show "$service" -p WorkingDirectory --value) == "$site" ]] ||
            die "Unexpected service path: $service"
        systemctl is-active --quiet "$service"
    done
    clean_checkout
    [[ $(app git remote get-url origin) == "$repo" ]] || die "Unexpected origin"
}

build() {
    local node
    nodebin=
    while read -r node; do
        [[ -x $node ]] || continue
        nodebin=${node%/*}
        if app "$node" -e '
            const [m,n] = process.versions.node.split(".").map(Number)
            process.exit(+!(m>=26 || m===24 && n>=11 || m===22 && n>=18))
        ' && app npm --version; then break; fi
        nodebin=
    done < <(printf '%s\n' "$node_root"/v*/bin/node | sort -Vr)
    [[ -n $nodebin ]] || die "Compatible aaPanel Node.js and npm required"
    stage=$(app mktemp -d "$home/update.XXXXXXXX")
    app git archive "$target" | app tar -x -C "$stage"
    (
        cd "$stage"
        app npm ci
        app npm run build
        app test -s public/build/manifest.json
        app cargo build --release --locked -j 1
        app test -x "$home/update-target/release/irboard-rust"
    )
}

snapshot() {
    local files=(.env "$bin" public/build "$db") suffix
    for suffix in -wal -shm -journal; do
        if [[ -e $db$suffix ]]; then files+=("$db$suffix"); fi
    done
    app tar -cf - "${files[@]}" > "$backup/runtime.tar"
    tar -tf "$backup/runtime.tar" >/dev/null
    printf '%s\n' "$old" > "$backup/revision"
}

restore() {
    # Only valid while all writers are stopped. Never rewind a live database.
    app git reset --keep "$old" || return 1
    app rm -f -- "$db-wal" "$db-shm" "$db-journal" || return 1
    app rm -rf -- public/build || return 1
    app tar -xf - < "$backup/runtime.tar" || return 1
    systemctl start "${services[@]}" || return 1
    echo "Restored $old from $backup" >&2
}

cleanup() {
    local result=$?
    trap - EXIT INT TERM
    set +e
    case "$phase" in
        stopping) systemctl start "${services[@]}" ;;
        deploying) restore || echo "Recovery incomplete. Check services and backup: $backup" >&2 ;;
        started) echo "Check systemd logs. No automatic database restore after start. Backup: $backup" >&2 ;;
    esac
    if [[ $stage == "$home"/update.???????? ]]; then app rm -rf -- "$stage"; fi
    exit "$result"
}

probe() {
    local code
    code=$(curl --noproxy '*' -sS -o /dev/null --max-time 5 -w '%{http_code}' "$@") || return 1
    [[ $code == 200 ]]
}

healthy() {
    local service
    for service in "${services[@]}"; do
        systemctl is-active --quiet "$service" || return 1
    done
    probe -H "Host: $domain" -H 'X-Forwarded-Proto: https' http://127.0.0.1:8000/up || return 1
    probe --resolve "$domain:443:127.0.0.1" "https://$domain/up" || return 1
    probe --resolve "$domain:443:127.0.0.1" "https://$domain/" || return 1
    probe --resolve "$domain:443:127.0.0.1" "https://$domain/build/manifest.json"
}

update() {
    preflight
    old=$(app git rev-parse HEAD)
    app git fetch --no-tags origin refs/heads/main
    target=$(app git rev-parse --verify 'FETCH_HEAD^{commit}')
    app git merge-base --is-ancestor "$old" "$target" || die "Not a fast-forward"
    echo "Installed: $old   GitHub main: $target"
    if [[ $old == "$target" || $1 == --check ]]; then
        healthy || die "Health check failed"
        return 0
    fi

    build
    preflight
    healthy || die "Existing site failed its health check. No changes deployed."
    [[ $(app git rev-parse HEAD) == "$old" ]] || die "Checkout changed during build"
    install -d -m 700 "$backups"
    backup=$(mktemp -d "$backups/update-$(date -u +%Y%m%d-%H%M%S)-XXXXXXXX")
    echo "Backup: $backup"
    phase=stopping
    systemctl stop "${services[@]}"
    snapshot
    phase=deploying
    app git merge --ff-only --no-overwrite-ignore "$target"
    app install -m 0755 "$home/update-target/release/irboard-rust" "$bin"
    app rm -rf -- public/build
    app cp -R "$stage/public/build" public/build
    app "./$bin" migrate --force
    app "./$bin" irboard:status

    phase=started
    systemctl start "${services[@]}"
    for _ in {1..15}; do
        if healthy; then
            phase=online
            echo "Update verified: $target"
            return 0
        fi
        sleep 2
    done
    die "Post-start health check failed"
}

main() {
    [[ $# == 2 && ($1 == --apply || $1 == --check) ]] ||
        die "Usage: update_aapanel.sh --check|--apply panel.example.com"
    [[ $EUID == 0 ]] || die "Run as root"
    export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
    umask 022
    configure "$2"
    exec 9>/run/irboard-update.lock
    flock -n 9 || die "Another update is running"
    trap cleanup EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM
    update "$1"
}

if [[ ${BASH_SOURCE[0]} == "$0" ]]; then main "$@"; fi
