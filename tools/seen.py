#!/usr/bin/env python3
"""Lists the API operations a client was seen using, from a capture.

    python tools/seen.py spec/jellyfin-12.4.0.json CAPTURE.jsonl /jellyfin > compat/seen/CLIENT.txt

CAPTURE.jsonl has one request a line with "method" and "path" (what the
capture proxy writes). Only operation IDs are written, so nothing private
(titles, tokens) leaves the capture. Requests that match no operation in the
spec are listed after a `# not in the spec` line, with their IDs and file
extensions replaced by placeholders.
"""

import json
import re
import sys


def template(path):
    rx, literal, rest = "(?i)^", 0, path
    while "{" in rest:
        open_ = rest.index("{")
        lit = rest[:open_]
        literal += len(lit)
        rx += re.escape(lit)
        close = rest.index("}", open_)
        rest = rest[close + 1:]
        rx += "([^/]+)" if rest.startswith(".") else "([^/]+?)"
    literal += len(rest)
    return re.compile(rx + re.escape(rest) + "$"), literal


def main():
    sys.path.insert(0, str(__import__("pathlib").Path(__file__).parent))
    from gen import load
    spec = load(sys.argv[1])
    base = sys.argv[3] if len(sys.argv) > 3 else ""
    routes = []
    for path, methods in spec["paths"].items():
        for method, op in methods.items():
            rx, lit = template(path)
            routes.append((lit, rx, method.upper(), op["operationId"]))
    routes.sort(key=lambda r: -r[0])
    seen, missing = {}, {}
    for line in open(sys.argv[2], encoding="utf-8"):
        r = json.loads(line)
        if "method" not in r:
            continue
        p = r["path"]
        if base and p.lower().startswith(base.lower()):
            p = p[len(base):] or "/"
        p = p.rstrip("/") or "/"
        for _, rx, m, oid in routes:
            if m == r["method"].upper() and rx.match(p):
                seen[oid] = seen.get(oid, 0) + 1
                break
        else:
            shape = re.sub(r"[0-9a-fA-F]{32}|[0-9a-fA-F]{8}(-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}", "{id}", p)
            shape = re.sub(r"/\d+(?=/|\.|$)", "/{n}", shape)
            key = f"{r['method'].upper()} {shape}"
            missing[key] = missing.get(key, 0) + 1
    for oid in sorted(seen):
        print(oid)
    if missing:
        print("# not in the spec")
        for k in sorted(missing):
            print(k)


if __name__ == "__main__":
    main()
