#!/usr/bin/env python3
"""Generates the third-party licences asset bundled in the Android APK.

Reads `cargo metadata --locked --format-version 1 --filter-platform aarch64-linux-android`
from stdin and extracts model attributions from `THIRD_PARTY.md` (passed as argv[1] or
resolved at `../THIRD_PARTY.md`). Each distinct licence text is included once below the
names of the crates that use it.
"""
import json
import os
import re
import sys


def load_model_attributions(third_party_path: str) -> str:
    if not os.path.isfile(third_party_path):
        sys.exit(f"licences.py: THIRD_PARTY.md not found at {third_party_path}")
    with open(third_party_path, encoding="utf-8") as f:
        content = f.read()
    m = re.search(
        r"^## 2\. Downloaded Neural Network Models.*?(?=^---\s*$|^## 3\.)",
        content,
        flags=re.MULTILINE | re.DOTALL,
    )
    if not m:
        sys.exit("licences.py: could not locate Section 2 (Downloaded Neural Network Models) in THIRD_PARTY.md")
    block = m.group(0).strip()
    # Convert Markdown headings/emphasis into clean plain text for the in-app viewer.
    lines = []
    for raw in block.splitlines():
        line = raw.rstrip()
        line = re.sub(r"^#{1,6}\s+", "", line)
        line = line.replace("**", "").replace("`", "")
        line = re.sub(r"<(https?://[^>]+)>", r"\1", line)
        lines.append(line)
    return "\n".join(lines).strip()


def load_tree_filter(tree_path: str) -> set[tuple[str, str]]:
    if not os.path.isfile(tree_path):
        sys.exit(f"licences.py: cargo tree file not found at {tree_path}")
    allowed: set[tuple[str, str]] = set()
    with open(tree_path, encoding="utf-8") as f:
        for raw in f:
            line = raw.strip()
            if not line:
                continue
            parts = line.split()
            if len(parts) >= 2 and parts[1].startswith("v"):
                allowed.add((parts[0], parts[1][1:]))
    if not allowed:
        sys.exit("licences.py: cargo tree output was empty")
    return allowed


def reachable_android_packages(meta: dict, tree_filter: set[tuple[str, str]] | None) -> list[dict]:
    packages_by_id = {p["id"]: p for p in meta.get("packages", [])}
    own_crates = {"tiny-dictate-android", "tiny-dictate-core", "tiny-dictate-linux"}

    if tree_filter is not None:
        result = [
            p
            for p in packages_by_id.values()
            if (p.get("name"), p.get("version")) in tree_filter
            and p.get("name") not in own_crates
        ]
    else:
        resolve = meta.get("resolve") or {}
        nodes_by_id = {n["id"]: n for n in resolve.get("nodes", [])}

        root_id = None
        for pid, pkg in packages_by_id.items():
            if pkg.get("name") == "tiny-dictate-android":
                root_id = pid
                break
        if not root_id or root_id not in nodes_by_id:
            sys.exit("licences.py: could not locate tiny-dictate-android in cargo metadata resolve graph")

        visited = set()
        stack = [root_id]
        while stack:
            cur = stack.pop()
            if cur in visited:
                continue
            visited.add(cur)
            node = nodes_by_id.get(cur)
            if not node:
                continue
            deps = node.get("deps")
            if deps is not None:
                for dep in deps:
                    dep_kinds = dep.get("dep_kinds") or []
                    if not dep_kinds or any(dk.get("kind") != "dev" for dk in dep_kinds):
                        stack.append(dep["pkg"])
            else:
                for dep_id in node.get("dependencies", []):
                    stack.append(dep_id)

        result = [
            packages_by_id[pid]
            for pid in visited
            if pid in packages_by_id and packages_by_id[pid].get("name") not in own_crates
        ]

    if not result:
        sys.exit("licences.py: resolved zero Rust dependency packages for tiny-dictate-android")
    if not any(p.get("name") == "tinyasr" for p in result):
        sys.exit("licences.py: vendored tinyasr crate missing from resolved Android dependencies")
    return sorted(result, key=lambda p: (p["name"].lower(), p["version"]))


def main() -> None:
    script_dir = os.path.dirname(os.path.abspath(__file__))
    third_party_path = sys.argv[1] if len(sys.argv) > 1 else os.path.join(script_dir, "..", "THIRD_PARTY.md")
    tree_filter = load_tree_filter(sys.argv[2]) if len(sys.argv) > 2 else None
    model_attributions = load_model_attributions(third_party_path)

    meta = json.load(sys.stdin)
    packages = reachable_android_packages(meta, tree_filter)

    texts: dict[str, list[str]] = {}
    no_file: list[str] = []
    apache = ""

    for p in packages:
        folder = os.path.dirname(p["manifest_path"])
        files = sorted(
            f
            for f in os.listdir(folder)
            if any(w in f.upper() for w in ("LICEN", "COPYING", "NOTICE"))
            and os.path.isfile(os.path.join(folder, f))
        )
        spdx = p.get("license") or "see crate licence file"
        name = f'{p["name"]} {p["version"]} ({spdx})'
        if not files:
            no_file.append(name)
            continue
        for f in files:
            with open(os.path.join(folder, f), encoding="utf-8", errors="replace") as t:
                text = "\n".join(line.rstrip() for line in t.read().strip().splitlines())
            if not text:
                continue
            if "TERMS AND CONDITIONS FOR USE" in text and "How to apply" in text:
                apache = apache or text
                continue
            texts.setdefault(text, []).append(name)

    if not apache:
        sys.exit("licences.py: found no Apache-2.0 licence text")

    sep = "\n\n" + "-" * 40 + "\n\n"
    out = []
    out.append(
        "Tiny Dictate is free software under the Apache License 2.0.\n"
        "This app bundles the following open-source libraries and uses optional on-demand neural models, "
        "with thanks to their authors."
    )
    out.append(
        "ANDROID, COMPOSE & KOTLIN LIBRARIES (Apache License 2.0)\n\n"
        "- AndroidX Core KTX, Lifecycle, Activity Compose\n"
        "- Jetpack Compose UI, Material 3, Material Icons Extended\n"
        "- Kotlin Standard Library & kotlinx.coroutines\n"
        "- JetBrains Annotations\n"
        "- Rust Standard Library (MIT or Apache License 2.0)"
    )
    out.append("MODEL ATTRIBUTIONS (from THIRD_PARTY.md)\n\n" + model_attributions)

    crate_lines = [
        f'- {p["name"]} {p["version"]}: {p.get("license") or "see licence text below"}'
        for p in packages
    ]
    out.append(
        'RUST CRATES IN THE ANDROID LIBRARY (including vendored tinyasr; "OR" means either licence may be chosen)\n\n'
        + "\n".join(crate_lines)
    )
    if no_file:
        out.append(
            "Crates whose source package did not include a separate licence file (covered by their declared SPDX licence above):\n\n"
            + "\n".join(f"- {n}" for n in no_file)
        )

    for text, names in texts.items():
        dedup_names = list(dict.fromkeys(names))
        out.append("\n".join(dedup_names) + "\n\n" + text)

    out.append("Apache License 2.0 (applies to Tiny Dictate, TinyASR, AndroidX/Compose, Kotlin, and crates naming Apache-2.0 above)\n\n" + apache)

    sys.stdout.write(sep.join(out) + "\n")


if __name__ == "__main__":
    main()
