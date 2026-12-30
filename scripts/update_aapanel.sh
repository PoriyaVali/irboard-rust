#!/usr/bin/env bash
# Run a reviewed, root-owned copy outside the application's writable tree.
# Supports both Git-checkout installs (.git in webroot) and artifact installs
# created by scripts/setup_aapanel.sh (.irboard-revision + private bare mirror).
set -euo pipefail

die() { echo "Irboard: $*" >&2; exit 1; }

configure() {
    domain=$1
    local label='[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?'
    [[ ${#domain} -le 253 && $domain =~ ^$label(\.$label)+$ ]] || die "Invalid domain"
    site=/www/wwwroot/$domain
    home=/home/irboard
    mirror=$home/repo.git
    node_root=/www/server/nodejs
    backups=/root/irboard-backups
    repo=https://github.com/PoriyaVali/irboard-rust.git
    services=(irboard-web irboard-queue irboard-schedule)
    bin=target/release/irboard-rust
    db=database/irboard.sqlite
    rev_file=.irboard-revision
    nodebin=/usr/bin
    install_mode=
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

ensure_mirror() {
    if [[ ! -e $mirror ]]; then
        app git clone --bare --quiet "$repo" "$mirror"
    fi
    [[ -d $mirror && ! -L $mirror ]] || die "Invalid bare mirror at $mirror"
    [[ $(app git --git-dir="$mirror" remote get-url origin) == "$repo" ]] ||
        die "Unexpected mirror origin"
}

git_src() {
    if [[ $install_mode == artifact ]]; then
        app git --git-dir="$mirror" "$@"
    else
        app git "$@"
    fi
}

preflight() {
    local service
    [[ -d $site && ! -L $site ]] || die "Expected site directory at $site"
    if [[ -d $site/.git && ! -L $site/.git ]]; then
        install_mode=git
    elif [[ -s $site/$rev_file && ! -L $site/$rev_file ]]; then
        install_mode=artifact
    else
        die "Expected a Git checkout or .irboard-revision artifact install at $site"
    fi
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
    if [[ $install_mode == git ]]; then
        clean_checkout
        [[ $(app git remote get-url origin) == "$repo" ]] || die "Unexpected origin"
    else
        local rev
        rev=$(tr -d '[:space:]' < "$rev_file")
        [[ $rev =~ ^[0-9a-f]{40}$ ]] || die "Invalid revision in $rev_file"
        ensure_mirror
    fi
}

read_installed_rev() {
    if [[ $install_mode == artifact ]]; then
        tr -d '[:space:]' < "$rev_file"
    else
        app git rev-parse HEAD
    fi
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
    git_src archive "$target" | app tar -x -C "$stage"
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
    local files=(.env "$bin" public/build "$db") suffix dir
    if [[ $install_mode == artifact ]]; then
        files+=("$rev_file")
        if [[ -d resources ]]; then files+=(resources); fi
        if [[ -d database/schema ]]; then files+=(database/schema); fi
        for dir in public/assets public/theme public/fonts; do
            if [[ -d $dir ]]; then files+=("$dir"); fi
        done
    fi
    for suffix in -wal -shm -journal; do
        if [[ -e $db$suffix ]]; then files+=("$db$suffix"); fi
    done
    app tar -cf - "${files[@]}" > "$backup/runtime.tar"
    tar -tf "$backup/runtime.tar" >/dev/null
    printf '%s\n' "$old" > "$backup/revision"
    printf '%s\n' "$install_mode" > "$backup/mode"
}

restore() {
    # Only valid while all writers are stopped. Never rewind a live database.
    if [[ $install_mode == git ]]; then
        app git reset --keep "$old" || return 1
    fi
    app rm -f -- "$db-wal" "$db-shm" "$db-journal" || return 1
    app rm -rf -- public/build || return 1
    if [[ $install_mode == artifact ]]; then
        app rm -rf -- resources/rules resources/views database/schema public/assets public/theme public/fonts || return 1
    fi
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

deploy_artifact_runtime() {
    local dir
    app mkdir -p resources database public
    if [[ -d $stage/resources/rules ]]; then
        app rm -rf -- resources/rules
        app cp -a "$stage/resources/rules" resources/rules
    fi
    if [[ -d $stage/resources/views ]]; then
        app rm -rf -- resources/views
        app cp -a "$stage/resources/views" resources/views
    fi
    if [[ -d $stage/database/schema ]]; then
        app rm -rf -- database/schema
        app cp -a "$stage/database/schema" database/schema
    fi
    for dir in assets theme fonts; do
        if [[ -d $stage/public/$dir ]]; then
            app rm -rf -- "public/$dir"
            app cp -a "$stage/public/$dir" "public/$dir"
        fi
    done
    printf '%s\n' "$target" | app bash -c 'umask 022; cat > "$1"' _ "$rev_file"
    app chmod 0644 "$rev_file"
}

update() {
    preflight
    old=$(read_installed_rev)
    git_src fetch --no-tags origin refs/heads/main
    target=$(git_src rev-parse --verify 'FETCH_HEAD^{commit}')
    git_src merge-base --is-ancestor "$old" "$target" || die "Not a fast-forward"
    echo "Mode: $install_mode   Installed: $old   GitHub main: $target"
    if [[ $old == "$target" || $1 == --check ]]; then
        healthy || die "Health check failed"
        return 0
    fi

    build
    preflight
    healthy || die "Existing site failed its health check. No changes deployed."
    [[ $(read_installed_rev) == "$old" ]] || die "Installed revision changed during build"
    install -d -m 700 "$backups"
    backup=$(mktemp -d "$backups/update-$(date -u +%Y%m%d-%H%M%S)-XXXXXXXX")
    echo "Backup: $backup"
    phase=stopping
    systemctl stop "${services[@]}"
    snapshot
    phase=deploying
    if [[ $install_mode == git ]]; then
        app git merge --ff-only --no-overwrite-ignore "$target"
    else
        deploy_artifact_runtime
    fi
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
