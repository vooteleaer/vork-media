#!/usr/bin/env python3
"""Generates Rust code for the Jellyfin API from its OpenAPI description.

    python tools/gen.py spec/jellyfin-12.4.0.json

writes crates/vork-jellyfin/src/generated/{models.rs,operations.rs}. The
output is committed; run this again when the spec changes and review the diff.

Models:
- an enum is a Rust enum of its string values, plus `Unrecognized` for values a
  newer client or server sends (must-ignore, vØrk ADR-0030);
- an object is a struct; a nullable property is `Option<T>` and left out when
  `None` (Jellyfin leaves nulls out); a non-nullable one is a plain `T`;
- operations from spec/extra.json (used by clients, not in the description)
  are merged in and marked `documented: false`;
- `oneOf` unions (WebSocket and SyncPlay messages) are `serde_json::Value` for now;
- `uuid` is `Guid` (32 hex digits, Jellyfin's "N" format), `date-time` a String.
"""

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "crates" / "vork-jellyfin" / "src" / "generated"

KEYWORDS = {
    "as", "break", "const", "continue", "crate", "else", "enum", "extern", "false", "fn", "for", "if", "impl", "in",
    "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super",
    "trait", "true", "type", "unsafe", "use", "where", "while", "async", "await", "dyn", "abstract", "become", "box",
    "do", "final", "macro", "override", "priv", "typeof", "unsized", "virtual", "yield", "try",
}


def snake(name: str) -> str:
    s = re.sub(r"([A-Z]+)([A-Z][a-z])", r"\1_\2", name)
    s = re.sub(r"([a-z0-9])([A-Z])", r"\1_\2", s)
    s = re.sub(r"[^A-Za-z0-9_]", "_", s).lower()
    if s[0].isdigit():
        s = "n_" + s
    if s in ("self", "super", "crate"):
        return s + "_"
    if s in KEYWORDS:
        return "r#" + s
    return s


def variant(value: str) -> str:
    parts = re.split(r"[^A-Za-z0-9]+", str(value))
    v = "".join(p[:1].upper() + p[1:] for p in parts if p)
    if not v:
        v = "Empty"
    if v[0].isdigit():
        v = "V" + v
    return v


def doc(text, indent=""):
    if not text:
        return ""
    lines = [l.rstrip() for l in str(text).strip().splitlines()]
    return "".join(f"{indent}/// {l}".rstrip() + "\n" for l in lines)


def ref_name(ref: str) -> str:
    return ref.rsplit("/", 1)[-1]


class Gen:
    def __init__(self, spec):
        self.spec = spec
        self.schemas = spec["components"]["schemas"]
        self.boxed = self.find_cycles()

    # Struct-to-struct edges that aren't through a collection: a cycle
    # among them needs a Box.
    def direct_refs(self, schema):
        out = []
        for p in (schema.get("properties") or {}).values():
            r = self.prop_ref(p)
            if r and "enum" not in self.schemas.get(r, {}):
                out.append(r)
        return out

    @staticmethod
    def prop_ref(p):
        if "$ref" in p:
            return ref_name(p["$ref"])
        if "allOf" in p and len(p["allOf"]) == 1 and "$ref" in p["allOf"][0]:
            return ref_name(p["allOf"][0]["$ref"])
        return None

    def find_cycles(self):
        graph = {n: set(self.direct_refs(s)) for n, s in self.schemas.items()}
        index, low, stack, on, comp = {}, {}, [], set(), {}
        counter = [0]
        sys.setrecursionlimit(10000)

        def strong(v):
            index[v] = low[v] = counter[0]
            counter[0] += 1
            stack.append(v)
            on.add(v)
            for w in graph.get(v, ()):
                if w not in index:
                    strong(w)
                    low[v] = min(low[v], low[w])
                elif w in on:
                    low[v] = min(low[v], index[w])
            if low[v] == index[v]:
                members = []
                while True:
                    w = stack.pop()
                    on.discard(w)
                    members.append(w)
                    if w == v:
                        break
                for m in members:
                    comp[m] = v
        for v in graph:
            if v not in index:
                strong(v)
        boxed = set()
        for v, ws in graph.items():
            for w in ws:
                if comp.get(v) == comp.get(w):
                    boxed.add((v, w))
        return boxed

    def rust_type(self, p, owner=None):
        r = self.prop_ref(p)
        if r:
            t = r
            if owner and (owner, r) in self.boxed:
                t = f"Box<{t}>"
            return t
        if "oneOf" in p or "anyOf" in p:
            return "serde_json::Value"
        t = p.get("type")
        f = p.get("format")
        if t == "string":
            if f == "uuid":
                return "Guid"
            if f == "binary":
                return "Vec<u8>"
            return "String"
        if t == "integer":
            return "i64" if f == "int64" else "i32"
        if t == "number":
            return "f32" if f == "float" else "f64"
        if t == "boolean":
            return "bool"
        if t == "array":
            return f"Vec<{self.rust_type(p.get('items') or {})}>"
        if t == "object" or "additionalProperties" in p:
            ap = p.get("additionalProperties")
            if isinstance(ap, dict) and ap:
                return f"std::collections::BTreeMap<String, {self.rust_type(ap)}>"
            if p.get("properties"):
                return "serde_json::Value"
            return "std::collections::BTreeMap<String, serde_json::Value>"
        return "serde_json::Value"

    def enum(self, name, s):
        values = s["enum"]
        out = doc(s.get("description"))
        out += "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]\n"
        out += f"pub enum {name} {{\n"
        seen = set()
        for v in values:
            vn = variant(v)
            while vn in seen:
                vn += "_"
            seen.add(vn)
            out += f'    #[serde(rename = "{v}")]\n    {vn},\n'
        other = "Unrecognized"
        while other in seen:
            other += "_"
        out += f"    /// A value this version doesn't know.\n    #[serde(other)]\n    {other},\n}}\n\n"
        default = s.get("default", values[0] if values else None)
        dv = variant(default) if default is not None else other
        out += f"impl Default for {name} {{\n    fn default() -> Self {{\n        {name}::{dv}\n    }}\n}}\n\n"
        return out

    def struct(self, name, s):
        if "oneOf" in s:
            return doc(s.get("description")) + f"pub type {name} = serde_json::Value;\n\n"
        props = s.get("properties") or {}
        out = doc(s.get("description"))
        out += "#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]\n#[serde(default)]\n"
        out += f"pub struct {name} {{\n"
        used = set()
        for pn, p in props.items():
            fname = snake(pn)
            while fname in used:
                fname += "_"
            used.add(fname)
            t = self.rust_type(p, owner=name)
            nullable = p.get("nullable", False) or (
                "allOf" in p and p.get("nullable", False))
            # A struct-typed field that isn't nullable still gets Option when
            # it's boxed for a cycle, so Default can't recurse forever.
            if t.startswith("Box<"):
                nullable = True
            out += doc(p.get("description"), "    ")
            if nullable:
                out += f'    #[serde(rename = "{pn}", skip_serializing_if = "Option::is_none")]\n'
                out += f"    pub {fname}: Option<{t}>,\n"
            else:
                out += f'    #[serde(rename = "{pn}")]\n'
                out += f"    pub {fname}: {t},\n"
        out += "}\n\n"
        return out

    def models(self):
        out = (
            "// Generated by tools/gen.py from the Jellyfin OpenAPI description. Do not edit.\n"
            "#![allow(clippy::all, non_camel_case_types, deprecated, rustdoc::all)]\n\n"
            "use serde::{Deserialize, Serialize};\n\nuse crate::Guid;\n\n"
        )
        for name in sorted(self.schemas):
            s = self.schemas[name]
            out += self.enum(name, s) if "enum" in s else self.struct(name, s)
        return out

    def param_type(self, sch):
        r = self.prop_ref(sch)
        if r:
            return r
        t = sch.get("type", "")
        if t == "array":
            return "[" + self.param_type(sch.get("items") or {}) + "]"
        return t + (":" + sch["format"] if "format" in sch else "")

    def operations(self):
        ops = []
        for path, methods in self.spec["paths"].items():
            for method, o in methods.items():
                ops.append((path, method.upper(), o))
        ops.sort(key=lambda x: (x[2].get("tags") or ["~"])[0] + x[2]["operationId"])
        out = (
            "// Generated by tools/gen.py from the Jellyfin OpenAPI description. Do not edit.\n\n"
            "use crate::operation::{Operation, Param, Place};\n\n"
            f'/// The API version these operations are from.\npub const API_VERSION: &str = "{self.spec["info"]["version"]}";\n\n'
            "/// Every operation of the API.\npub static OPERATIONS: &[Operation] = &[\n"
        )
        for path, method, o in ops:
            params = []
            for pr in o.get("parameters", []):
                place = {"path": "Path", "query": "Query", "header": "Header"}.get(pr["in"], "Query")
                params.append(
                    f'Param {{ name: "{pr["name"]}", place: Place::{place}, required: {str(pr.get("required", False)).lower()}, '
                    f'ty: "{self.param_type(pr.get("schema") or {})}" }}'
                )
            body = None
            content = (o.get("requestBody") or {}).get("content") or {}
            for ct in ("application/json", "text/plain", "image/*"):
                if ct in content:
                    sch = content[ct].get("schema") or {}
                    body = self.param_type(sch) or ct
                    break
            resp = None
            for code in ("200", "204"):
                r = (o.get("responses") or {}).get(code)
                if r is not None:
                    c = r.get("content") or {}
                    if "application/json" in c:
                        resp = self.param_type(c["application/json"].get("schema") or {})
                    elif c:
                        resp = next(iter(c))
                    else:
                        resp = "" if code == "204" else None
                    break
            auth = bool(o.get("security"))
            tag = (o.get("tags") or [""])[0]
            out += "    Operation {\n"
            out += f'        id: "{o["operationId"]}",\n        method: "{method}",\n        path: "{path}",\n        tag: "{tag}",\n'
            out += f"        documented: {str('x-vork-source' not in o).lower()},\n"
            out += f"        auth: {str(auth).lower()},\n        deprecated: {str(bool(o.get('deprecated'))).lower()},\n"
            out += "        params: &[" + ", ".join(params) + "],\n"
            out += f'        body: {"Some(" + json.dumps(body) + ")" if body else "None"},\n'
            out += f'        response: {"Some(" + json.dumps(resp) + ")" if resp is not None else "None"},\n'
            out += "    },\n"
        out += "];\n"
        return out


def load(spec_path):
    """The spec, with spec/extra.json's operations (used by clients, missing
    from the description) merged in."""
    spec = json.loads(Path(spec_path).read_text(encoding="utf-8"))
    extra = Path(spec_path).parent / "extra.json"
    if extra.exists():
        for path, methods in json.loads(extra.read_text(encoding="utf-8"))["paths"].items():
            target = spec["paths"].setdefault(path, {})
            for method, op in methods.items():
                assert method not in target, f"extra.json repeats {method} {path}"
                target[method] = op
    return spec


def main():
    spec = load(sys.argv[1])
    g = Gen(spec)
    OUT.mkdir(parents=True, exist_ok=True)
    (OUT / "models.rs").write_text(g.models(), encoding="utf-8", newline="\n")
    (OUT / "operations.rs").write_text(g.operations(), encoding="utf-8", newline="\n")
    print(f"{len(g.schemas)} schemas, {sum(len(m) for m in spec['paths'].values())} operations, {len(g.boxed)} boxed edges")


if __name__ == "__main__":
    main()
