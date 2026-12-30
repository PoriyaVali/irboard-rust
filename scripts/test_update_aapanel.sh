#!/usr/bin/env bash
# Local Git remote and real SQLite, no root, network, actual builds or daemons.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/update_aapanel.sh
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
export GIT_AUTHOR_NAME=Test GIT_AUTHOR_EMAIL=test@example.org
export GIT_COMMITTER_NAME=Test GIT_COMMITTER_EMAIL=test@example.org
export GIT_CONFIG_GLOBAL=/dev/null

git init -q -b main "$root/origin"
cd "$root/origin"
printf '.env\n/target\n/public/build\n*.sqlite*\n' > .gitignore
echo old > version
git add .
git commit -qm old
previous=$(git rev-parse HEAD)
echo new > version
git commit -qam new
next=$(git rev-parse HEAD)

# shellcheck disable=SC2317
systemctl() {
    case $1 in
        show) echo "$site" ;;
        stop|start) echo "$1" >> "$log" ;;
        is-active) return 0 ;;
        *) return 1 ;;
    esac
}
# shellcheck disable=SC2317
curl() { if [[ $scenario == unhealthy && -e $log || $scenario == offline ]]; then echo 502; else echo 200; fi; }
# shellcheck disable=SC2317
sleep() { :; }
# shellcheck disable=SC2317
app() {
    case $1 in
        tar) if [[ $scenario == backup_error && $2 == -cf ]]; then return 1; fi; command "$@" ;;
        npm) if [[ $2 != run ]]; then return 0; fi; mkdir -p public/build; echo new > public/build/manifest.json ;;
        cargo)
            [[ $scenario != build_error ]] || return 1
            mkdir -p "$home/update-target/release"
            cp "$root/candidate" "$home/update-target/release/irboard-rust"
            ;;
        *) "$@" ;;
    esac
}

cat > "$root/candidate" <<'BIN'
#!/usr/bin/env bash
set -eu
if [[ $* == 'migrate --force' ]]; then
    python3 -c 'import sqlite3; c=sqlite3.connect("database/irboard.sqlite"); c.execute("CREATE TABLE extra(id INTEGER)")'
    [[ $scenario != migration_error ]]
else
    [[ $* == irboard:status ]]
fi
BIN
chmod +x "$root/candidate"

for scenario in check same dirty divergent offline build_error backup_error migration_error success unhealthy; do
    export scenario
    previous_local=
    configure panel.example.com
    home=$root/$scenario
    site=$home/site
    repo=$root/origin
    node_root=$home/node
    backups=$home/backups
    log=$home/actions
    mkdir -p "$node_root/v26/bin"
    ln -s /bin/true "$node_root/v26/bin/node"
    git clone -q "$repo" "$site"
    cd "$site"
    if [[ $scenario != same ]]; then git reset -q --hard "$previous"; fi
    mkdir -p database public/build target/release
    printf 'APP_URL=https://panel.example.com\nDATABASE_URL=sqlite://database/irboard.sqlite?mode=rwc\nAPP_KEY=keep\n' > .env
    chmod 600 .env
    echo old > public/build/manifest.json
    echo old > "$bin"
    chmod +x "$bin"
    python3 -c 'import sqlite3; sqlite3.connect("database/irboard.sqlite").execute("CREATE TABLE original(id INTEGER)")'
    cp "$db" "$home/original"
    mode=--apply
    case $scenario in
        check) mode=--check ;;
        dirty) echo local > local.txt ;;
        divergent) echo local > version; git commit -qam local; previous_local=$(git rev-parse HEAD) ;;
    esac
    set +e
    (
        set -e
        trap cleanup EXIT
        update "$mode"
    ) > "$home/output" 2>&1
    status=$?
    set -e
    cat "$home/output"
    case $scenario in
        same|success|check) [[ $status == 0 ]] ;;
        *) [[ $status != 0 ]] ;;
    esac
    case $scenario in
        migration_error|backup_error|success|unhealthy) [[ $(cat "$log") == $'stop\nstart' ]] ;;
        *) [[ ! -e $log ]] ;;
    esac
    if [[ $scenario == success || $scenario == unhealthy ]]; then
        [[ $(git rev-parse HEAD) == "$next" && $(cat public/build/manifest.json) == new ]]
        cmp "$bin" "$root/candidate"
        tar -xOf "$backups"/update-*/runtime.tar "$db" | cmp - "$home/original"
        python3 -c 'import sqlite3; sqlite3.connect("database/irboard.sqlite").execute("SELECT * FROM extra")'
    else
        [[ $scenario == same || $(git rev-parse HEAD) == "${previous_local:-$previous}" ]]
        [[ $(cat "$bin") == old && $(cat public/build/manifest.json) == old ]]
        cmp "$db" "$home/original"
    fi
    grep -qx 'APP_KEY=keep' .env
    [[ $(stat -c %a .env) == 600 ]]
    echo "PASS: $scenario"
done
