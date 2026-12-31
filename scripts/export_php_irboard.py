#!/usr/bin/env python3
"""Export a legacy PHP Irboard (MariaDB / MySQL) database into the JSON format
consumed by `cargo run --locked -- irboard:import <dump.json>`.

Zero third-party Python packages required (stdlib + system `mysql` or `mariadb` CLI).

Usage examples:
    python3 scripts/export_php_irboard.py \\
        --env-file /var/www/irboard/.env \\
        --php-root /var/www/irboard \\
        --output irboard-export.json

    python3 scripts/export_php_irboard.py \\
        --host 127.0.0.1 --port 3306 --user irboard --password secret --database irboard \\
        --output irboard-export.json
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path
from typing import Any

SERVER_TABLES: list[tuple[str, str]] = [
    ("v2_server_vless", "vless"),
    ("v2_server_vmess", "vmess"),
    ("v2_server_trojan", "trojan"),
    ("v2_server_shadowsocks", "shadowsocks"),
    ("v2_server_hysteria", "hysteria"),
    ("v2_server_tuic", "tuic"),
    ("v2_server_anytls", "anytls"),
    ("v2_server_v2node", "v2node"),
    ("v2_server_mdns", "mdns"),
    ("v2_server_trusttunnel", "trusttunnel"),
    ("v2_server_ssr", "ssr"),
    ("v2_server_socks5", "socks5"),
    ("v2_server_http", "http"),
    ("v2_server_snell", "snell"),
    ("v2_server_wireguard", "wireguard"),
    ("v2_server_shadowquic", "shadowquic"),
    ("v2_server_gostrelay", "gostrelay"),
    ("v2_server_ssh", "ssh"),
    ("v2_server_mieru", "mieru"),
    ("v2_server_sudoku", "sudoku"),
    ("v2_server_masque", "masque"),
    ("v2_server_openvpn", "openvpn"),
    ("v2_server_tailscale", "tailscale"),
    ("v2_server_zerotier", "zerotier"),
    ("v2_server_easytier", "easytier"),
]


def parse_env_file(path: Path) -> dict[str, str]:
    env: dict[str, str] = {}
    if not path.is_file():
        return env
    for raw_line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, val = line.split("=", 1)
        key = key.strip()
        val = val.strip()
        if len(val) >= 2 and val[0] == val[-1] and val[0] in ("'", '"'):
            val = val[1:-1]
        env[key] = val
    return env


def unescape_mysql_field(raw: str) -> str | None:
    if raw == r"\N":
        return None
    out: list[str] = []
    i = 0
    n = len(raw)
    while i < n:
        ch = raw[i]
        if ch == "\\" and i + 1 < n:
            nxt = raw[i + 1]
            if nxt == "n":
                out.append("\n")
            elif nxt == "r":
                out.append("\r")
            elif nxt == "t":
                out.append("\t")
            elif nxt == "0":
                out.append("\0")
            elif nxt == "\\":
                out.append("\\")
            else:
                out.append(nxt)
            i += 2
        else:
            out.append(ch)
            i += 1
    return "".join(out)


def parse_mysql_tsv(output: str) -> list[dict[str, str | None]]:
    lines = output.splitlines()
    if not lines:
        return []
    headers = lines[0].split("\t")
    rows: list[dict[str, str | None]] = []
    for line in lines[1:]:
        parts = line.split("\t")
        if len(parts) < len(headers):
            parts.extend([r"\N"] * (len(headers) - len(parts)))
        row = {headers[idx]: unescape_mysql_field(parts[idx]) for idx in range(len(headers))}
        rows.append(row)
    return rows


def to_int(val: Any, default: int | None = None) -> int | None:
    if val is None or val == "":
        return default
    try:
        return int(val)
    except (ValueError, TypeError):
        try:
            return int(float(val))
        except (ValueError, TypeError):
            return default


def to_bool(val: Any, default: bool = False) -> bool:
    if val is None or val == "":
        return default
    if isinstance(val, bool):
        return val
    return str(val).strip().lower() in ("1", "true", "yes", "on")


def to_json_val(val: Any, default: Any) -> Any:
    if val is None or val == "":
        return default
    if not isinstance(val, str):
        return val
    try:
        return json.loads(val)
    except json.JSONDecodeError:
        return default


class MysqlRunner:
    def __init__(self, binary: str, host: str, port: int, user: str, password: str, database: str):
        self.binary = binary
        self.host = host
        self.port = port
        self.user = user
        self.password = password
        self.database = database

    def query(self, sql: str) -> list[dict[str, str | None]]:
        cmd = [
            self.binary,
            "--batch",
            "--default-character-set=utf8mb4",
            "-h",
            self.host,
            "-P",
            str(self.port),
            "-u",
            self.user,
            self.database,
            "-e",
            sql,
        ]
        env = os.environ.copy()
        if self.password:
            env["MYSQL_PWD"] = self.password
        proc = subprocess.run(cmd, env=env, capture_output=True, text=True, check=False)
        if proc.returncode != 0:
            raise RuntimeError(f"MySQL query failed ({proc.returncode}): {proc.stderr.strip()}")
        return parse_mysql_tsv(proc.stdout)

    def tables(self) -> set[str]:
        rows = self.query("SHOW TABLES;")
        result: set[str] = set()
        for row in rows:
            for value in row.values():
                if value:
                    result.add(value)
        return result


def parse_php_v2board_config(php_root: Path) -> dict[str, Any]:
    cfg_path = php_root / "config" / "v2board.php"
    if not cfg_path.is_file():
        return {}
    # Try php CLI first for exact array parsing; fall back to regex for simple scalars.
    php_bin = shutil.which("php")
    if php_bin:
        code = f"$c = include {json.dumps(str(cfg_path))}; echo json_encode($c, JSON_UNESCAPED_UNICODE);"
        proc = subprocess.run([php_bin, "-r", code], capture_output=True, text=True, check=False)
        if proc.returncode == 0 and proc.stdout.strip():
            try:
                parsed = json.loads(proc.stdout)
                if isinstance(parsed, dict):
                    return parsed
            except json.JSONDecodeError:
                pass
    text = cfg_path.read_text(encoding="utf-8", errors="replace")
    out: dict[str, Any] = {}
    for m in re.finditer(r"['\"]([a-zA-Z0-9_]+)['\"]\s*=>\s*(['\"])(.*?)\2", text):
        out[m.group(1)] = m.group(3)
    for m in re.finditer(r"['\"]([a-zA-Z0-9_]+)['\"]\s*=>\s*(\d+)\b", text):
        out.setdefault(m.group(1), int(m.group(2)))
    return out


def normalize_server_row(proto: str, row: dict[str, str | None]) -> dict[str, Any]:
    known_core = {
        "id",
        "name",
        "host",
        "port",
        "server_port",
        "show",
        "sort",
        "rate",
        "group_id",
        "route_id",
        "parent_id",
        "tags",
        "network",
        "network_settings",
        "networkSettings",
        "tls",
        "tls_settings",
        "tlsSettings",
        "encryption",
        "encryption_settings",
        "flow",
        "cipher",
        "protocol_settings",
        "created_at",
        "updated_at",
    }
    proto_settings = to_json_val(row.get("protocol_settings"), {})
    if not isinstance(proto_settings, dict):
        proto_settings = {}
    for key, val in row.items():
        if key not in known_core and val is not None and val != "":
            parsed = to_json_val(val, val)
            proto_settings.setdefault(key, parsed)
    return {
        "type": proto,
        "name": row.get("name") or f"{proto}-{row.get('id') or 'node'}",
        "host": row.get("host") or row.get("server") or "127.0.0.1",
        "port": to_int(row.get("port"), 443),
        "server_port": to_int(row.get("server_port"), to_int(row.get("port"), 443)),
        "show": to_bool(row.get("show"), True),
        "sort": to_int(row.get("sort"), 0),
        "rate": row.get("rate") or "1",
        "group_id": to_json_val(row.get("group_id"), []),
        "route_id": to_json_val(row.get("route_id"), []),
        "parent_id": to_int(row.get("parent_id")),
        "tags": to_json_val(row.get("tags"), []),
        "network": row.get("network") or "tcp",
        "network_settings": to_json_val(row.get("network_settings") or row.get("networkSettings"), {}),
        "tls": to_int(row.get("tls"), 1),
        "tls_settings": to_json_val(row.get("tls_settings") or row.get("tlsSettings"), {}),
        "encryption": row.get("encryption") or "",
        "encryption_settings": to_json_val(row.get("encryption_settings"), {}),
        "flow": row.get("flow") or "",
        "cipher": row.get("cipher") or "",
        "protocol_settings": proto_settings,
    }


def export_database(runner: MysqlRunner, php_root: Path | None) -> dict[str, Any]:
    tables = runner.tables()
    settings: dict[str, Any] = {}
    if php_root:
        settings.update(parse_php_v2board_config(php_root))

    if "settings" in tables:
        for row in runner.query("SELECT * FROM `settings`;"):
            k = row.get("key") or row.get("name")
            if k:
                settings[k] = row.get("value") or ""

    if "v2_bot_settings" in tables:
        for row in runner.query("SELECT * FROM `v2_bot_settings`;"):
            k = row.get("key")
            if k:
                settings[f"bot_{k}"] = row.get("value") or ""

    if "v2_card_payment_config" in tables:
        cfg_rows = runner.query("SELECT * FROM `v2_card_payment_config` LIMIT 1;")
        if cfg_rows:
            c = cfg_rows[0]
            if c.get("card_number"):
                settings["card_payment_card_number"] = c["card_number"]
            if c.get("card_holder"):
                settings["card_payment_card_holder"] = c["card_holder"]
            if c.get("bank_name"):
                settings["card_payment_bank_name"] = c["bank_name"]
            if c.get("enable") is not None:
                settings["card_payment_enable"] = "1" if to_bool(c.get("enable")) else "0"

    plans: list[dict[str, Any]] = []
    if "v2_plan" in tables:
        for row in runner.query("SELECT * FROM `v2_plan` ORDER BY id ASC;"):
            plans.append(
                {
                    "id": to_int(row.get("id"), 0),
                    "name": row.get("name") or "Plan",
                    "group_id": to_int(row.get("group_id")),
                    "transfer_enable": to_int(row.get("transfer_enable"), 50),
                    "content": row.get("content") or "",
                    "sort": to_int(row.get("sort"), 0),
                    "show": to_bool(row.get("show"), True),
                    "renew": to_bool(row.get("renew"), True),
                    "carry_over_days": to_bool(row.get("carry_over_days")),
                    "custom_key": row.get("custom_key") or None,
                    "capacity_limit": to_int(row.get("capacity_limit")),
                    "speed_limit": to_int(row.get("speed_limit")),
                    "device_limit": to_int(row.get("device_limit")),
                    "reset_traffic_method": to_int(row.get("reset_traffic_method")),
                    "month_price": to_int(row.get("month_price")),
                    "quarter_price": to_int(row.get("quarter_price")),
                    "half_year_price": to_int(row.get("half_year_price")),
                    "year_price": to_int(row.get("year_price")),
                    "two_year_price": to_int(row.get("two_year_price")),
                    "three_year_price": to_int(row.get("three_year_price")),
                    "onetime_price": to_int(row.get("onetime_price")),
                    "reset_price": to_int(row.get("reset_price")),
                }
            )

    users: list[dict[str, Any]] = []
    if "v2_user" in tables:
        for row in runner.query("SELECT * FROM `v2_user` ORDER BY id ASC;"):
            if not row.get("email"):
                continue
            # Only an explicit SQL NULL represents an unlimited term.
            expiry = row.get("expired_at", 0)
            users.append(
                {
                    "id": to_int(row.get("id"), 0),
                    "name": row.get("name") or "",
                    "email": row["email"],
                    "password": row.get("password") or "",
                    "uuid": row.get("uuid") or "",
                    "token": row.get("token") or "",
                    "plan_id": to_int(row.get("plan_id")),
                    "transfer_enable": to_int(row.get("transfer_enable"), 0),
                    "u": to_int(row.get("u"), 0),
                    "d": to_int(row.get("d"), 0),
                    "expired_at": None if expiry in (None, "NULL") else int(expiry),
                    "group_id": to_int(row.get("group_id")),
                    "device_limit": to_int(row.get("device_limit")),
                    "speed_limit": to_int(row.get("speed_limit")),
                    "auto_renewal": to_bool(row.get("auto_renewal")),
                    "remind_expire": to_bool(row.get("remind_expire"), True),
                    "remind_traffic": to_bool(row.get("remind_traffic"), True),
                    "balance": to_int(row.get("balance"), 0),
                    "commission_balance": to_int(row.get("commission_balance"), 0),
                    "discount": to_int(row.get("discount"), 0),
                    "is_admin": to_int(row.get("is_admin"), 0),
                    "is_staff": to_int(row.get("is_staff"), 0),
                    "banned": to_int(row.get("banned"), 0),
                    "telegram_id": to_int(row.get("telegram_id")),
                    "loyalty_points": to_int(row.get("loyalty_points"), 0),
                }
            )

    nodes: list[dict[str, Any]] = []
    for table_name, proto in SERVER_TABLES:
        if table_name in tables:
            for row in runner.query(f"SELECT * FROM `{table_name}` ORDER BY id ASC;"):
                nodes.append(normalize_server_row(proto, row))

    groups: list[dict[str, Any]] = []
    if "v2_server_group" in tables:
        for row in runner.query("SELECT * FROM `v2_server_group` ORDER BY id ASC;"):
            groups.append(
                {
                    "id": to_int(row.get("id"), 0),
                    "name": row.get("name") or "Group",
                    "addon_enabled": to_bool(row.get("addon_enabled"), False),
                    "price_per_gb": to_int(row.get("price_per_gb"), 0),
                    "addon_note": row.get("addon_note") or "",
                }
            )

    routes: list[dict[str, Any]] = []
    if "v2_server_route" in tables:
        for row in runner.query("SELECT * FROM `v2_server_route` ORDER BY id ASC;"):
            routes.append(
                {
                    "id": to_int(row.get("id")),
                    "remarks": row.get("remarks") or "Route",
                    "match": to_json_val(row.get("match"), []),
                    "action": row.get("action") or "block",
                    "action_value": row.get("action_value"),
                }
            )

    coupons: list[dict[str, Any]] = []
    if "v2_coupon" in tables:
        for row in runner.query("SELECT * FROM `v2_coupon` ORDER BY id ASC;"):
            coupons.append(
                {
                    "code": row.get("code") or "",
                    "name": row.get("name") or "Coupon",
                    "type": to_int(row.get("type"), 2),
                    "value": to_int(row.get("value"), 0),
                    "show": to_bool(row.get("show"), True),
                    "limit_use": to_int(row.get("limit_use")),
                    "limit_use_with_user": to_int(row.get("limit_use_with_user")),
                    "limit_plan_ids": to_json_val(row.get("limit_plan_ids") or row.get("limit_plan_id"), []),
                    "limit_period": to_json_val(row.get("limit_period"), []),
                    "is_gift": to_bool(row.get("is_gift"), False),
                    "used_count": to_int(row.get("used_count"), 0),
                    "started_at": to_int(row.get("started_at"), 0),
                    "ended_at": to_int(row.get("ended_at"), 0),
                }
            )

    giftcards: list[dict[str, Any]] = []
    if "v2_giftcard" in tables:
        for row in runner.query("SELECT * FROM `v2_giftcard` ORDER BY id ASC;"):
            giftcards.append(
                {
                    "code": row.get("code") or "",
                    "name": row.get("name") or "Giftcard",
                    "type": to_int(row.get("type"), 1),
                    "value": to_int(row.get("value"), 0),
                    "plan_id": to_int(row.get("plan_id")),
                    "limit_use": to_int(row.get("limit_use"), 1),
                    "used_count": to_int(row.get("used_count"), 0),
                    "started_at": to_int(row.get("started_at"), 0),
                    "ended_at": to_int(row.get("ended_at"), 0),
                }
            )

    notices: list[dict[str, Any]] = []
    if "v2_notice" in tables:
        for row in runner.query("SELECT * FROM `v2_notice` ORDER BY id ASC;"):
            notices.append(
                {
                    "title": row.get("title") or "",
                    "content": row.get("content") or "",
                    "img_url": row.get("img_url"),
                    "show": to_bool(row.get("show"), True),
                    "target_email": row.get("target_email"),
                }
            )

    knowledge: list[dict[str, Any]] = []
    if "v2_knowledge" in tables:
        for row in runner.query("SELECT * FROM `v2_knowledge` ORDER BY id ASC;"):
            knowledge.append(
                {
                    "language": row.get("language") or "fa-IR",
                    "category": row.get("category") or "عمومی",
                    "title": row.get("title") or "",
                    "body": row.get("body") or "",
                    "sort": to_int(row.get("sort"), 0),
                    "show": to_bool(row.get("show"), True),
                }
            )

    products: list[dict[str, Any]] = []
    if "v2_product" in tables:
        for row in runner.query("SELECT * FROM `v2_product` ORDER BY id ASC;"):
            products.append(
                {
                    "name": row.get("name") or "",
                    "category": row.get("category") or "دیجیتال",
                    "description": row.get("description") or "",
                    "icon": row.get("icon"),
                    "price": to_int(row.get("price"), 0),
                    "delivery_mode": row.get("delivery_mode") or "stock",
                    "fields": to_json_val(row.get("fields"), []),
                    "show": to_bool(row.get("show"), True),
                    "sort": to_int(row.get("sort"), 0),
                }
            )

    music_sections: list[dict[str, Any]] = []
    if "v2_music_section" in tables:
        for row in runner.query("SELECT * FROM `v2_music_section` ORDER BY id ASC;"):
            music_sections.append(
                {
                    "name": row.get("name") or "",
                    "icon": row.get("icon") or "",
                    "image": row.get("image"),
                    "color": row.get("color"),
                    "sort": to_int(row.get("sort"), 0),
                    "show": to_bool(row.get("show"), True),
                }
            )

    music_tracks: list[dict[str, Any]] = []
    if "v2_music_track" in tables:
        for row in runner.query("SELECT * FROM `v2_music_track` ORDER BY id ASC;"):
            music_tracks.append(
                {
                    "title": row.get("title") or "",
                    "artist": row.get("artist") or "",
                    "album": row.get("album") or "",
                    "hash": row.get("hash") or "",
                    "format": row.get("format") or "mp3",
                    "size": to_int(row.get("size"), 0),
                    "duration": to_int(row.get("duration"), 0),
                    "cover": row.get("cover"),
                    "color": row.get("color"),
                    "stream_url": row.get("stream_url"),
                    "lyrics": row.get("lyrics"),
                    "play_count": to_int(row.get("play_count") or row.get("plays"), 0),
                    "download_count": to_int(row.get("download_count") or row.get("downloads"), 0),
                    "like_count": to_int(row.get("like_count") or row.get("likes"), 0),
                    "show": to_bool(row.get("show"), True),
                }
            )

    bot_channels: list[dict[str, Any]] = []
    if "v2_bot_channels" in tables:
        for row in runner.query("SELECT * FROM `v2_bot_channels` ORDER BY id ASC;"):
            bot_channels.append(
                {
                    "chat_id": row.get("chat_id") or "",
                    "title": row.get("title") or "کانال",
                    "invite_link": row.get("invite_link") or "",
                    "enabled": to_bool(row.get("enabled"), True),
                }
            )

    apps: list[dict[str, Any]] = []
    banners: list[dict[str, Any]] = []
    if php_root:
        for candidate in (
            php_root / "storage" / "app" / "appstore.json",
            php_root / "resources" / "rules" / "custom.appstore.json",
        ):
            if candidate.is_file():
                try:
                    raw_store = json.loads(candidate.read_text(encoding="utf-8"))
                    if isinstance(raw_store, dict):
                        for cat in raw_store.get("categories", []) or []:
                            cat_key = cat.get("key") or "general"
                            cat_title = cat.get("title") or "برنامه‌ها"
                            for app in cat.get("apps", []) or []:
                                apps.append(
                                    {
                                        "slug": app.get("slug") or "",
                                        "category": cat_key,
                                        "category_title": cat_title,
                                        "name": app.get("name") or "App",
                                        "description": app.get("description") or "",
                                        "icon": app.get("icon"),
                                        "download_url": app.get("download_url") or "",
                                        "version": app.get("version") or "",
                                        "size": str(app.get("size") or ""),
                                        "platforms": app.get("platforms") or ["android"],
                                        "show": True,
                                    }
                                )
                        for banner in raw_store.get("banners", []) or []:
                            banners.append(
                                {
                                    "title": banner.get("title") or "",
                                    "image_url": banner.get("image_url") or "",
                                    "link_url": banner.get("link_url"),
                                    "show": True,
                                }
                            )
                        break
                except (OSError, json.JSONDecodeError):
                    pass

    return {
        "schema_version": 2,
        "settings": settings,
        "plans": plans,
        "users": users,
        "nodes": nodes,
        "groups": groups,
        "routes": routes,
        "coupons": coupons,
        "giftcards": giftcards,
        "notices": notices,
        "knowledge": knowledge,
        "products": products,
        "apps": apps,
        "banners": banners,
        "music_sections": music_sections,
        "music_tracks": music_tracks,
        "bot_channels": bot_channels,
    }


def run_self_test() -> int:
    sample_tsv = "id\tname\tnotes\tparent_id\n1\tLine1\\nLine2\tTab\\tHere\t\\N\n"
    rows = parse_mysql_tsv(sample_tsv)
    assert len(rows) == 1
    assert rows[0]["name"] == "Line1\nLine2"
    assert rows[0]["notes"] == "Tab\tHere"
    assert rows[0]["parent_id"] is None
    node = normalize_server_row(
        "vless",
        {
            "id": "7",
            "name": "DE-Reality",
            "host": "de.example.com",
            "port": "443",
            "tls": "2",
            "tls_settings": '{"server_name":"cdn.example.com","public_key":"abc"}',
            "group_id": '["1"]',
        },
    )
    assert node["type"] == "vless"
    assert node["tls"] == 2
    assert node["tls_settings"]["public_key"] == "abc"
    print("export_php_irboard.py self-test OK")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Export PHP Irboard MariaDB/MySQL tables to Irboard Rust JSON format."
    )
    parser.add_argument("--env-file", type=Path, help="Path to PHP Irboard .env file")
    parser.add_argument("--php-root", type=Path, help="Optional PHP Irboard root dir (reads config/v2board.php & appstore.json)")
    parser.add_argument("--host", help="Database host (overrides .env DB_HOST)")
    parser.add_argument("--port", type=int, help="Database port (overrides .env DB_PORT)")
    parser.add_argument("--user", help="Database username (overrides .env DB_USERNAME)")
    parser.add_argument("--password", help="Database password (overrides .env DB_PASSWORD)")
    parser.add_argument("--database", help="Database name (overrides .env DB_DATABASE)")
    parser.add_argument("--mysql-bin", help="Path to mysql or mariadb CLI binary")
    parser.add_argument("-o", "--output", type=Path, default=Path("irboard-export.json"), help="Output JSON file path")
    parser.add_argument("--self-test", action="store_true", help="Run internal parser self-test and exit")
    args = parser.parse_args()

    if args.self_test:
        return run_self_test()

    env_vals = parse_env_file(args.env_file) if args.env_file else {}
    host = args.host or env_vals.get("DB_HOST", "127.0.0.1")
    port = args.port or int(env_vals.get("DB_PORT", "3306"))
    user = args.user or env_vals.get("DB_USERNAME", "root")
    password = args.password if args.password is not None else env_vals.get("DB_PASSWORD", "")
    database = args.database or env_vals.get("DB_DATABASE", "")
    if not database:
        print("Error: --database or DB_DATABASE in --env-file is required.", file=sys.stderr)
        return 2

    binary = args.mysql_bin or shutil.which("mariadb") or shutil.which("mysql")
    if not binary:
        print("Error: neither `mariadb` nor `mysql` CLI was found in PATH.", file=sys.stderr)
        return 2

    php_root = args.php_root or (args.env_file.parent if args.env_file else None)
    runner = MysqlRunner(binary, host, port, user, password, database)
    payload = export_database(runner, php_root)
    args.output.write_text(json.dumps(payload, ensure_ascii=False, indent=2), encoding="utf-8")

    summary = {k: len(v) for k, v in payload.items() if isinstance(v, (list, dict))}
    print(f"Exported to {args.output}: {json.dumps(summary, ensure_ascii=False)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
