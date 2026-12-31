"""Compare the original API declarations with Rust route:list, without PHP.

Run from the project root after cargo build --locked. Only reads the pinned
reference on GitHub. A matching route does not verify its implementation.
"""
import re
import subprocess
from collections import Counter
from itertools import chain
from urllib.request import urlopen

REVISION = "8fde8ad5f1a97548d2c750695079e1f829bf100e"
BASE = f"https://raw.githubusercontent.com/PoriyaVali/irboard/{REVISION}/app/Http/Routes"
GROUPS = ["Admin", "Client", "Guest", "Mirror", "Passport", "Staff", "Test", "User"]


def reference():
    for group in GROUPS:
        with urlopen(f"{BASE}/V1/{group}Route.php", timeout=30) as response:
            source = response.read().decode()
        root = "/api/v1" + ("" if group == "Test" else "/" + group.lower())
        nested = ""
        for line in source.splitlines():
            prefix = re.search(r"'prefix'\s*=>\s*'(server/[^']+)'", line)
            if prefix:
                nested = "/" + prefix[1]
            if line.strip() == "});":
                nested = ""
            if not re.match(r"\s*\$router->(?:get|post|match|any|put|patch|delete)\b", line):
                continue
            route = re.search(r"->(get|post|match)\s*\(\s*(\[[^]]+\],\s*)?['\"]([^'\"]+)", line)
            if not route:
                raise ValueError(f"Unrecognized route: {line}")
            methods = re.findall("get|post", route[2] or route[1])
            for method in methods:
                yield group, method.upper(), root + nested + "/" + route[3].lstrip("/")


def server_reference():
    """Resolve the pinned server dispatchers to their public request actions."""
    controllers = ["Deepbwork", "ShadowsocksTidalab", "TrojanTidalab", "UniProxy"]
    for version in ("V1", "V2"):
        with urlopen(f"{BASE}/{version}/ServerRoute.php", timeout=30) as response:
            routes = response.read().decode()
        expected = "/{class}/{action}" if version == "V1" else "/config"
        if f"->any('{expected}'" not in routes or "'prefix' => 'server'" not in routes:
            raise ValueError(f"Unexpected {version} server dispatcher")
        for name in controllers if version == "V1" else ["Server"]:
            url = f"{BASE.rsplit('/', 1)[0]}/Controllers/{version}/Server/{name}Controller.php"
            with urlopen(url, timeout=30) as response:
                source = response.read().decode()
            actions = re.findall(r"public\s+function\s+(\w+)\s*\(Request\s+\$request\)", source)
            actions = [action for action in actions if action != "__construct"]
            if not actions:
                raise ValueError(f"No request handlers for {name}")
            if version == "V2":
                if actions != ["config"]:
                    raise ValueError("Review V2 dispatcher")
                yield "ServerV2", "ANY", "/api/v2/server/config"
                continue
            for action in actions:
                for alias in (name, name[0].lower() + name[1:]):
                    yield "ServerV1", "ANY", f"/api/v1/server/{alias}/{action}"


def main():
    output = subprocess.check_output(["target/debug/irboard-rust", "route:list"], text=True)
    routes = []
    for line in output.splitlines():
        if "/api/" not in line:
            continue
        method, path, *_ = line.split()
        pattern = "[^/]+".join(map(re.escape, re.split(r"\{[^}]+\}", path)))
        routes.append((method.split("|"), re.compile(pattern)))
    counts = Counter()
    missing = []
    for group, method, path in chain(reference(), server_reference()):
        counts[group] += 1
        if not any(method in verbs and regex.fullmatch(path) for verbs, regex in routes):
            missing.append(f"{method} {path}")
    print(dict(counts), sum(counts.values()), "checked,", len(missing), "missing")
    if missing or set(counts) != set(GROUPS) | {"ServerV1", "ServerV2"}:
        raise SystemExit("\n".join(missing) or "Missing route group")


if __name__ == "__main__":
    main()
