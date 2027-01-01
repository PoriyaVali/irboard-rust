#!/usr/bin/env python3
"""Write everything a PHP Irboard panel knows into one file for `irboard:import`.

Runs on the host of the PHP panel, changes nothing there and needs Python 3.6 or newer and the
`mysql` (or `mariadb`) client, nothing else:

    python3 export_php_irboard.py --php-root /www/wwwroot/irboard -o irboard-export.jsonl

The file holds one JSON object per line, so that hundreds of thousands of traffic rows can be
written and read row by row:

    {"irboard": "php-export", "version": 3, "config": {...}, "env": {...}, ...}   the panel's files
    {"table": "v2_user", "row": {"id": 1, "expired_at": null, ...}}               a row as it is
    {"end": {"v2_user": 19, ...}}                                                 how many there were

The rows are PHP's own, column by column: what they mean is known to the importer alone. All of
them come from one moment (one transaction), and the last line says that nothing is missing.
"""

import argparse
import binascii
import collections
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time

FORMAT = "php-export"
VERSION = 3

# Of no use to another panel: Laravel's own bookkeeping, and copies that are made again.
SKIPPED = ("cache", "failed_jobs", "jobs", "migrations", "password_resets", "sessions", "v2_mirror_export")
LOGS = ("sms_logs", "v2_log", "v2_mail_log", "v2_sms_log")

# The settings a PHP panel takes from .env. Its database password is not among them.
ENV_KEYS = (
    "APP_KEY",
    "APP_NAME",
    "APP_URL",
    "EXCHANGE_FALLBACK_RATE",
    "EXCHANGE_RELAY_URL",
    "GOOGLE_ID",
    "GOOGLE_REDIRECT_URI",
    "GOOGLE_SECRET",
    "MAIL_ENCRYPTION",
    "MAIL_FROM_ADDRESS",
    "MAIL_FROM_NAME",
    "MAIL_HOST",
    "MAIL_PASSWORD",
    "MAIL_PORT",
    "MAIL_USERNAME",
    "MIRROR_SYNC_SECRET",
)

WHOLE_NUMBERS = ("tinyint", "smallint", "mediumint", "int", "integer", "bigint", "year")
# Written as text, so that no digit is lost.
OTHER_NUMBERS = ("decimal", "numeric", "float", "double")

CLIENTS = (
    "mariadb",
    "mysql",
    "/www/server/mysql/bin/mariadb",
    "/www/server/mysql/bin/mysql",
    "/usr/local/mysql/bin/mysql",
)


class ExportError(Exception):
    """Something the administrator has to see to; the message is for them."""


# ── .env and PHP's configuration files ───────────────────────────────────────


def read_text(path):
    with io.open(path, encoding="utf-8", errors="replace") as file:
        return file.read()


def parse_env(text):
    values = {}
    for line in text.splitlines():
        match = re.match(r"\s*(?:export\s+)?([A-Za-z_][A-Za-z0-9_.]*)\s*=\s*(.*?)\s*$", line)
        if not match:
            continue
        name, value = match.groups()
        if value[:1] in ("'", '"'):
            quote = value[0]
            closed = re.match(r"%s((?:[^%s\\]|\\.)*)%s" % (quote, quote, quote), value)
            value = closed.group(1) if closed else value[1:]
            if quote == '"':
                value = re.sub(r"\\(.)", lambda m: {"n": "\n", "r": "\r", "t": "\t"}.get(m.group(1), m.group(1)), value)
        else:
            value = re.sub(r"(^|\s+)#.*$", "", value)
        if value.lower() in ("null", "(null)"):
            value = ""
        values[name] = value
    return values


PHP_TOKEN = re.compile(
    r"""\s*(?:
        (?P<comment>//[^\n]*|\#[^\n]*|/\*.*?\*/)
      | (?P<single>'(?:[^'\\]|\\.)*')
      | (?P<double>"(?:[^"\\$]|\\.)*")
      | (?P<number>-?(?:\d+\.\d*(?:[eE][+-]?\d+)?|\.\d+|\d+(?:[eE][+-]?\d+)?))
      | (?P<word>[A-Za-z_][A-Za-z0-9_]*)
      | (?P<sign>=>|[()\[\],;.])
    )""",
    re.VERBOSE | re.DOTALL,
)


class PhpArray(object):
    """Reads `return array(…);` as `var_export` writes it, which is how the panel saves its settings."""

    def __init__(self, text):
        text = re.sub(r"^\s*<\?php", "", text)
        self.tokens = []
        at = 0
        while text[at:].strip() not in ("", "?>"):
            match = PHP_TOKEN.match(text, at)
            if not match:
                raise ValueError("unexpected PHP at %r" % text[at : at + 40])
            at = match.end()
            if match.lastgroup != "comment":
                self.tokens.append((match.lastgroup, match.group(match.lastgroup)))
        self.at = 0

    def peek(self):
        return self.tokens[self.at] if self.at < len(self.tokens) else (None, None)

    def take(self, wanted=None):
        kind, text = self.peek()
        if kind is None or (wanted is not None and text.lower() != wanted):
            raise ValueError("expected %r, found %r" % (wanted, text))
        self.at += 1
        return kind, text

    def read(self):
        self.take("return")
        value = self.value()
        if self.peek()[1] == ";":
            self.take()
        if self.peek()[0] is not None:
            raise ValueError("more than one value")
        return value

    def value(self):
        value = self.single_value()
        while self.peek()[1] == ".":
            self.take()
            value = str(value) + str(self.single_value())
        return value

    def single_value(self):
        kind, text = self.take()
        if kind == "single":
            return re.sub(r"\\([\\'])", r"\1", text[1:-1])
        if kind == "double":
            known = {"n": "\n", "r": "\r", "t": "\t", "0": "\0"}
            return re.sub(r"\\(.)", lambda m: known.get(m.group(1), m.group(1)), text[1:-1])
        if kind == "number":
            return float(text) if re.search(r"[.eE]", text) else int(text)
        word = text.lower()
        if kind == "word" and word in ("true", "false", "null"):
            return {"true": True, "false": False, "null": None}[word]
        if word == "array":
            self.take("(")
            return self.items(")")
        if text == "[":
            return self.items("]")
        raise ValueError("unexpected %r" % text)

    def items(self, end):
        items = collections.OrderedDict()
        free = 0
        while self.peek()[1] != end:
            value = self.value()
            if self.peek()[1] == "=>":
                self.take()
                key, value = value, self.value()
            else:
                key = free
            if isinstance(key, int):
                free = max(free, key + 1)
            items[str(key)] = value
            if self.peek()[1] != end:
                self.take(",")
        self.take(end)
        if list(items) == [str(number) for number in range(len(items))]:
            return list(items.values())
        return items


def read_php_config(path, php):
    """The array a PHP configuration file returns."""
    if not os.path.isfile(path):
        return {}
    try:
        value = PhpArray(read_text(path)).read()
    except ValueError as problem:
        # Edited by hand: then only PHP itself knows what it says.
        value = ask_php(path, php)
        if value is None:
            raise ExportError("فایل تنظیمات خوانده نشد: {} ({})".format(path, problem))
    return value if isinstance(value, dict) else {}


def ask_php(path, php):
    binary = shutil.which(php or "php")
    if not binary:
        return None
    code = "$value = include $argv[1]; echo json_encode($value, JSON_UNESCAPED_UNICODE | JSON_PRESERVE_ZERO_FRACTION);"
    process = subprocess.Popen([binary, "-r", code, path], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    output, _ = process.communicate()
    try:
        value = json.loads(output.decode("utf-8"), object_pairs_hook=collections.OrderedDict)
    except ValueError:
        return None
    return value if process.returncode == 0 else None


def read_json(path):
    if not os.path.isfile(path):
        return None
    try:
        return json.loads(read_text(path), object_pairs_hook=collections.OrderedDict)
    except ValueError as problem:
        raise ExportError("فایل {} خوانده نشد: {}".format(path, problem))


def read_panel(root, env, php):
    """What the panel keeps in files instead of its database."""
    panel = collections.OrderedDict()
    panel["env"] = collections.OrderedDict((key, env[key]) for key in ENV_KEYS if env.get(key))
    if not root:
        return panel
    panel["config"] = read_php_config(os.path.join(root, "config", "v2board.php"), php)
    themes = os.path.join(root, "config", "theme")
    panel["themes"] = collections.OrderedDict(
        (name[:-4], read_php_config(os.path.join(themes, name), php))
        for name in sorted(os.listdir(themes) if os.path.isdir(themes) else [])
        if name.endswith(".php")
    )
    rules = os.path.join(root, "resources", "rules")
    panel["rules"] = collections.OrderedDict(
        (name, read_text(os.path.join(rules, name)))
        for name in sorted(os.listdir(rules) if os.path.isdir(rules) else [])
        if name.startswith("custom.") and os.path.isfile(os.path.join(rules, name))
    )
    panel["store"] = read_json(os.path.join(root, "storage", "appstore", "apps.json"))
    panel["streams"] = read_json(os.path.join(root, "storage", "app", "music-streams.json"))
    return panel


# ── The database ─────────────────────────────────────────────────────────────


class Database(object):
    """Asks through the command line client, which every host of a PHP panel has."""

    def __init__(self, binary, name, host, port, user, password, socket):
        self.name = name
        self.password = password
        self.command = [
            binary,
            "--batch",
            "--raw",
            "--skip-column-names",
            "--quick",
            "--default-character-set=utf8mb4",
            "--max-allowed-packet=1073741824",
            "--user=" + user,
        ]
        if socket:
            self.command.append("--socket=" + socket)
        else:
            self.command += ["--host=" + host, "--port=" + str(port)]
        self.command.append(name)

    def lines(self, sql):
        """The answers of one run of the client, line by line, never all of them in memory."""
        environment = dict(os.environ)
        environment["MYSQL_PWD"] = self.password
        with tempfile.TemporaryFile() as script, tempfile.TemporaryFile() as errors:
            script.write(sql.encode("utf-8"))
            script.seek(0)
            process = subprocess.Popen(
                self.command, stdin=script, stdout=subprocess.PIPE, stderr=errors, env=environment
            )
            finished = False
            try:
                for line in process.stdout:
                    yield line.rstrip(b"\n")
                finished = True
            finally:
                if not finished:
                    process.kill()
                process.stdout.close()
                failed = process.wait() != 0
            if failed:
                errors.seek(0)
                raise ExportError("خواندن پایگاه داده ناموفق بود: " + errors.read().decode("utf-8", "replace").strip())

    def tables(self):
        """Every table of the database with its columns and their types."""
        tables = collections.OrderedDict()
        for line in self.lines(
            "SELECT HEX(TABLE_NAME), HEX(COLUMN_NAME), LOWER(DATA_TYPE) FROM information_schema.COLUMNS"
            " JOIN information_schema.TABLES USING (TABLE_SCHEMA, TABLE_NAME)"
            " WHERE TABLE_SCHEMA = DATABASE() AND TABLE_TYPE = 'BASE TABLE'"
            " ORDER BY TABLE_NAME, ORDINAL_POSITION;"
        ):
            table, column, kind = line.split(b"\t")
            columns = tables.setdefault(from_hex(table), [])
            columns.append((from_hex(column), kind.decode("ascii")))
        return tables

    def rows(self, tables):
        """Every row of [tables] as (table, row), all of them as they were at one moment."""
        names = list(tables)
        script = [
            "SET SESSION TRANSACTION ISOLATION LEVEL REPEATABLE READ;",
            "START TRANSACTION WITH CONSISTENT SNAPSHOT;",
        ]
        for number, table in enumerate(names):
            script.append("SELECT '#', %d;" % number)
            script.append(select(table, tables[table]))
        script.append("COMMIT;")
        table = columns = None
        for line in self.lines("\n".join(script)):
            fields = line.split(b"\t")
            # No value of ours begins with this sign: they are digits or N.
            if fields[0] == b"#":
                table = names[int(fields[1])]
                columns = tables[table]
                continue
            if len(fields) != len(columns):
                raise ExportError("پاسخ پایگاه داده برای جدول {} خوانا نیست".format(table))
            yield table, collections.OrderedDict(
                (name, value_of(field, kind, table, name)) for field, (name, kind) in zip(fields, columns)
            )


def quoted(name):
    return "`" + name.replace("`", "``") + "`"


def select(table, columns):
    """Texts come as hexadecimal digits: nothing in them can be taken for a tab, an end of line or
    the client's word for NULL, whatever the server's version is."""
    wanted = []
    for name, kind in columns:
        column = quoted(name)
        text = column if kind in WHOLE_NUMBERS + OTHER_NUMBERS else "HEX(CONVERT(%s USING utf8mb4))" % column
        wanted.append("IF(%s IS NULL, 'N', %s)" % (column, text))
    order = " ORDER BY `id`" if any(name == "id" for name, _ in columns) else ""
    return "SELECT %s FROM %s%s;" % (", ".join(wanted), quoted(table), order)


def from_hex(field):
    return binascii.unhexlify(field).decode("utf-8", "replace")


def value_of(field, kind, table, column):
    if field == b"N":
        return None
    if field == b"NULL":
        # The server gives up on a text whose digits do not fit into one packet.
        raise ExportError(
            "متنی در {}.{} بزرگ‌تر از max_allowed_packet پایگاه داده است؛ این مقدار را در تنظیمات MySQL بیشتر کنید"
            " (مثلاً 256M) و دوباره اجرا کنید".format(table, column)
        )
    if kind in WHOLE_NUMBERS:
        return int(field)
    if kind in OTHER_NUMBERS:
        return field.decode("ascii")
    return from_hex(field)


# ── The file ─────────────────────────────────────────────────────────────────


def write_line(file, value):
    file.write(json.dumps(value, ensure_ascii=False, separators=(",", ":")))
    file.write("\n")


def write_export(path, panel, database, logs=True):
    """Writes the file and returns how many rows of each table are in it."""
    tables = database.tables()
    if "v2_user" not in tables or "v2_plan" not in tables:
        raise ExportError("پایگاه دادهٔ {} متعلق به پنل Irboard نیست: جدول v2_user را ندارد".format(database.name))
    left_out = [name for name in tables if name in SKIPPED or (name in LOGS and not logs)]
    for name in left_out:
        del tables[name]
    head = collections.OrderedDict([("irboard", FORMAT), ("version", VERSION), ("exported_at", int(time.time()))])
    head["left_out"] = left_out
    head.update(panel)
    counts = collections.OrderedDict((name, 0) for name in tables)

    # It holds passwords and keys, so nobody else may read it, and it gets its name when it is whole.
    partial = path + ".part"
    descriptor = os.open(partial, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    os.fchmod(descriptor, 0o600)
    try:
        with io.open(descriptor, "w", encoding="utf-8", newline="\n") as file:
            write_line(file, head)
            for table, row in database.rows(tables):
                write_line(file, collections.OrderedDict([("table", table), ("row", row)]))
                counts[table] += 1
            write_line(file, {"end": counts})
        os.rename(partial, path)
    except BaseException:
        os.unlink(partial)
        raise
    return counts


def find_client(wanted):
    for name in (wanted,) if wanted else CLIENTS:
        found = shutil.which(name)
        if found:
            return found
    raise ExportError("برنامهٔ mysql یا mariadb پیدا نشد؛ مسیرش را با --mysql-bin بدهید")


def export(args):
    root = args.php_root
    env_file = args.env_file
    if not root and env_file:
        root = os.path.dirname(os.path.abspath(env_file))
    if not root and not args.database and os.path.isfile("artisan"):
        root = os.getcwd()
    if root and not os.path.isfile(os.path.join(root, "artisan")):
        raise ExportError("در {} پنل PHP پیدا نشد (فایل artisan نیست)".format(root))
    if root and not env_file:
        env_file = os.path.join(root, ".env")
    if env_file and not os.path.isfile(env_file):
        raise ExportError("فایل {} پیدا نشد".format(env_file))
    env = parse_env(read_text(env_file)) if env_file else {}

    name = args.database or env.get("DB_DATABASE")
    if not name:
        raise ExportError("پوشهٔ پنل PHP را با --php-root بدهید")
    database = Database(
        find_client(args.mysql_bin),
        name,
        args.host or env.get("DB_HOST") or "127.0.0.1",
        args.port or env.get("DB_PORT") or 3306,
        args.user or env.get("DB_USERNAME") or "root",
        args.password if args.password is not None else env.get("DB_PASSWORD", ""),
        args.socket or env.get("DB_SOCKET"),
    )
    panel = read_panel(root, env, args.php_bin)
    if not root:
        say("هشدار: بدون --php-root تنظیمات پنل، فروشگاه و کلیدهای .env در خروجی نیست.")
    elif "APP_KEY" not in panel["env"]:
        say("هشدار: APP_KEY در .env نیست؛ کالاهای دیجیتال بدون آن خوانده نمی‌شوند.")
    counts = write_export(args.output, panel, database, logs=not args.no_logs)

    say("خروجی آماده شد: {}".format(os.path.abspath(args.output)))
    say("{} ردیف از {} جدول، {:.1f} مگابایت".format(
        sum(counts.values()), sum(1 for count in counts.values() if count), os.path.getsize(args.output) / 1048576.0
    ))
    for title, tables in (
        ("کاربر", ("v2_user",)),
        ("پلن", ("v2_plan",)),
        ("سفارش", ("v2_order",)),
        ("نود", tuple(t for t in counts if t.startswith("v2_server_") and t not in ("v2_server_group", "v2_server_route"))),
        ("تیکت", ("v2_ticket",)),
    ):
        say("  {}: {}".format(title, sum(counts.get(table, 0) for table in tables)))
    say("این فایل رمزها و کلیدهای پنل را دارد: فقط به سرور جدید بدهید و پس از انتقال پاکش کنید.")


def say(text):
    """Persian also where the terminal claims to know nothing but ASCII."""
    sys.stdout.flush()
    sys.stdout.buffer.write((text + "\n").encode("utf-8"))
    sys.stdout.buffer.flush()


def main(arguments=None):
    parser = argparse.ArgumentParser(description="Export a PHP Irboard panel for `irboard:import`.")
    parser.add_argument("--php-root", help="folder of the PHP panel: settings, keys and database access are read from it")
    parser.add_argument("--env-file", help="the panel's .env, when it is not in that folder")
    parser.add_argument("-o", "--output", default="irboard-export.jsonl", help="file to write (default: %(default)s)")
    parser.add_argument("--no-logs", action="store_true", help="leave out the request, mail and SMS logs")
    parser.add_argument("--host", help="database host instead of DB_HOST")
    parser.add_argument("--port", type=int, help="database port instead of DB_PORT")
    parser.add_argument("--socket", help="database socket instead of host and port")
    parser.add_argument("--user", help="database user instead of DB_USERNAME")
    parser.add_argument("--password", help="database password instead of DB_PASSWORD")
    parser.add_argument("--database", help="database name instead of DB_DATABASE")
    parser.add_argument("--mysql-bin", help="the mysql or mariadb client, when it is not in PATH")
    parser.add_argument("--php-bin", help="the php program, for settings somebody edited by hand")
    try:
        export(parser.parse_args(arguments))
    except ExportError as problem:
        sys.stderr.flush()
        sys.stderr.buffer.write(("خطا: %s\n" % problem).encode("utf-8"))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
