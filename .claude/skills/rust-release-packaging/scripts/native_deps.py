"""List the crates that link or build native code for one target, from `cargo metadata`.

Usage (from the workspace root):
    cargo metadata --format-version 1 --filter-platform x86_64-unknown-linux-gnu > meta.json
    python native_deps.py meta.json

Prints every crate reachable through normal or build dependencies that has a `links` key, ends
in `-sys`, or is a native build helper (cc, cmake, pkg-config, bindgen, system-deps), with its
enabled features. A -sys crate whose features include `dlopen` (or a crate using libloading /
x11rb `dl-libxcb`) needs no -dev package at build time, but its library must exist at run time.
"""
import json
import sys

HELPERS = {"pkg-config", "cc", "cmake", "bindgen", "system-deps"}


def main() -> None:
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    meta = json.load(open(sys.argv[1], encoding="utf-8"))
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    roots = [meta["resolve"]["root"]] if meta["resolve"].get("root") else list(meta["workspace_members"])
    seen, stack = set(), list(roots)
    while stack:
        node_id = stack.pop()
        if node_id in seen:
            continue
        seen.add(node_id)
        for dep in nodes[node_id]["deps"]:
            if any(kind["kind"] in (None, "build") for kind in dep["dep_kinds"]):
                stack.append(dep["pkg"])
    for node_id in sorted(seen, key=lambda i: packages[i]["name"]):
        package = packages[node_id]
        name = package["name"]
        if package.get("links") or name.endswith("-sys") or name in HELPERS:
            print(f"{name:28} {package['version']:10} links={package.get('links')} features={nodes[node_id]['features']}")


if __name__ == "__main__":
    main()
