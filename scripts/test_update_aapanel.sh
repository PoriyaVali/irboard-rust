#!/usr/bin/env bash
# Local Git remote and real SQLite, no root, network, actual builds or daemons.
set -euo pipefail
cd "$(dirname "$0")/.."
# shellcheck source=scripts/update_aapanel.sh
source scripts/update_aapanel.sh
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
export GIT_AUTHOR_NAME=Test GIT_AUTHOR_EMAIL=test@example.org
export GIT_COMMITTER_NAME=Test GIT_COMMITTER_EMAIL=test@example.org
export GIT_CONFIG_GLOBAL=/dev/null

git init -q -b main "$root/origin"
cd "$root/origin"
printf '.env\n/target\n/public/build\n*.sqlite*\n' > .gitignore
mkdir -p resources/rules resources/views database/schema public/assets/admin public/theme/default
echo old > version
echo old-rule > resources/rules/clash.yaml
echo old-view > resources/views/app.html
echo old-schema > database/schema/sqlite.sql
echo old-admin-umi > public/assets/admin/umi.js
echo old-user-umi > public/theme/default/config.json
git add .
git commit -qm old
previous=$(git rev-parse HEAD)
echo new > version
echo new-rule > resources/rules/clash.yaml
echo new-view > resources/views/app.html
echo new-schema > database/schema/sqlite.sql
echo new-admin-umi > public/assets/admin/umi.js
echo new-user-umi > public/theme/default/config.json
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
    [[ $scenario != migration_error && $scenario != artifact_migration_error ]]
else
    [[ $* == irboard:status ]]
fi
BIN
chmod +x "$root/candidate"

# 1. Git-checkout mode scenarios (PR #2 compatibility)
for scenario in check same dirty divergent offline build_error backup_error migration_error success unhealthy; do
    export scenario
    previous_local=
    configure panel.example.com
    home=$root/$scenario
    site=$home/site
    mirror=$home/repo.git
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

# 2. Artifact-install mode scenarios (PR #1 -> PR #2 bridge)
for scenario in artifact_check artifact_success artifact_migration_error; do
    export scenario
    configure panel.example.com
    home=$root/$scenario
    site=$home/site
    mirror=$home/repo.git
    repo=$root/origin
    node_root=$home/node
    backups=$home/backups
    log=$home/actions
    mkdir -p "$node_root/v26/bin" "$site/database/schema" "$site/public/build" "$site/public/assets/admin" "$site/public/theme/default" "$site/target/release" "$site/resources/rules" "$site/resources/views"
    ln -s /bin/true "$node_root/v26/bin/node"
    cd "$site"
    printf 'APP_URL=https://panel.example.com\nDATABASE_URL=sqlite://database/irboard.sqlite?mode=rwc\nAPP_KEY=keep\n' > .env
    chmod 600 .env
    printf '%s\n' "$previous" > "$rev_file"
    chmod 644 "$rev_file"
    echo old > public/build/manifest.json
    echo old-admin-umi > public/assets/admin/umi.js
    echo old-user-umi > public/theme/default/config.json
    echo old > "$bin"
    echo old-rule > resources/rules/clash.yaml
    echo old-view > resources/views/app.html
    echo old-schema > database/schema/sqlite.sql
    chmod +x "$bin"
    python3 -c 'import sqlite3; sqlite3.connect("database/irboard.sqlite").execute("CREATE TABLE original(id INTEGER)")'
    cp "$db" "$home/original"
    mode=--apply
    if [[ $scenario == artifact_check ]]; then mode=--check; fi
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
        artifact_check|artifact_success) [[ $status == 0 ]] ;;
        artifact_migration_error) [[ $status != 0 ]] ;;
    esac
    [[ ! -d $site/.git && -d $mirror ]]
    if [[ $scenario == artifact_success ]]; then
        [[ $(cat "$log") == $'stop\nstart' ]]
        [[ $(cat "$rev_file") == "$next" && $(cat public/build/manifest.json) == new ]]
        [[ $(cat public/assets/admin/umi.js) == new-admin-umi && $(cat public/theme/default/config.json) == new-user-umi ]]
        [[ $(cat resources/rules/clash.yaml) == new-rule && $(cat resources/views/app.html) == new-view ]]
        [[ $(cat database/schema/sqlite.sql) == new-schema ]]
        cmp "$bin" "$root/candidate"
        tar -xOf "$backups"/update-*/runtime.tar "$db" | cmp - "$home/original"
        python3 -c 'import sqlite3; sqlite3.connect("database/irboard.sqlite").execute("SELECT * FROM extra")'
    elif [[ $scenario == artifact_migration_error ]]; then
        [[ $(cat "$log") == $'stop\nstart' ]]
        [[ $(cat "$rev_file") == "$previous" && $(cat public/build/manifest.json) == old ]]
        [[ $(cat public/assets/admin/umi.js) == old-admin-umi && $(cat public/theme/default/config.json) == old-user-umi ]]
        [[ $(cat resources/rules/clash.yaml) == old-rule && $(cat resources/views/app.html) == old-view ]]
        [[ $(cat database/schema/sqlite.sql) == old-schema ]]
        [[ $(cat "$bin") == old ]]
        cmp "$db" "$home/original"
    else
        [[ ! -e $log ]]
        [[ $(cat "$rev_file") == "$previous" && $(cat public/build/manifest.json) == old ]]
        [[ $(cat public/assets/admin/umi.js) == old-admin-umi && $(cat public/theme/default/config.json) == old-user-umi ]]
        cmp "$db" "$home/original"
    fi
    grep -qx 'APP_KEY=keep' .env
    [[ $(stat -c %a .env) == 600 && $(stat -c %a "$rev_file") == 644 ]]
    echo "PASS: $scenario"
done
echo "aaPanel updater tests passed"
