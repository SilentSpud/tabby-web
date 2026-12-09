#!/usr/bin/env python3
"""Seed crates/app/locales/<code>.yml from the desktop app's JSON catalogs.

A key is seeded when its English text in en.yml is exactly a key of <tabby>/locale/<code>.json (a flat map from the
English source text to its translation). Nothing else is translated. Keys already in a locale file are kept, so hand
edits survive a re-run.

    python3 scripts/seed_translations.py              # vendor/tabby/locale
    python3 scripts/seed_translations.py ../tabby/locale
"""
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LOCALES = ROOT / "crates" / "app" / "locales"
CODES = """af-ZA id-ID cs-CZ da-DK de-DE en-GB en-US es-ES fr-FR hr-HR it-IT pl-PL pt-PT pt-BR sv-SE tr-TR bg-BG ru-RU
sr-SP uk-UA ja-JP ko-KR zh-CN zh-TW""".split()


def read_yml(path):
    """The subset of YAML the locale files use: nested maps whose leaves are double-quoted strings."""
    flat, stack = {}, []
    for line in path.read_text(encoding="utf-8").splitlines():
        body = line.lstrip()
        if not body or body.startswith("#"):
            continue
        indent = len(line) - len(body)
        while stack and stack[-1][0] >= indent:
            stack.pop()
        m = re.match(r'("(?:[^"\\]|\\.)*"|[^:]+):\s*(.*)$', body)
        key, value = m.group(1), m.group(2)
        key = json.loads(key) if key.startswith('"') else key
        if key == "_version":
            continue
        if not value:
            stack.append((indent, key))
            continue
        flat[".".join([k for _, k in stack] + [key])] = json.loads(value)
    return flat


def read_catalog(path):
    """English source text -> translation; untranslated strings are absent, and `id.*` keys never match English."""
    return {k: v for k, v in json.loads(path.read_text(encoding="utf-8")).items() if isinstance(v, str) and v}


def to_icu(text):
    return re.sub(r"%\{(\w+)\}", r"{\1}", text)


def from_icu(text):
    return re.sub(r"\{(\w+)\}", r"%{\1}", text)


def write_yml(path, code, flat):
    tree = {}
    for key, value in flat.items():
        node = tree
        *parents, leaf = key.split(".")
        for p in parents:
            node = node.setdefault(p, {})
        node[leaf] = value

    lines = [
        f"# Seeded from the desktop app's {code}.json by scripts/seed_translations.py; edit freely.",
        "# Keys left out fall back to en.yml.",
        "_version: 1",
    ]

    def emit(node, depth):
        for k, v in node.items():
            name = json.dumps(k) if k in ("yes", "no", "on", "off", "true", "false") else k
            if isinstance(v, dict):
                lines.append("  " * depth + f"{name}:")
                emit(v, depth + 1)
            else:
                lines.append("  " * depth + f"{name}: {json.dumps(v, ensure_ascii=False)}")

    emit(tree, 0)
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")


def main():
    catalogs = Path(sys.argv[1] if len(sys.argv) > 1 else ROOT / "vendor" / "tabby" / "locale")
    english = read_yml(LOCALES / "en.yml")
    for code in CODES:
        source = catalogs / f"{code}.json"
        if code == "en-US" or not source.exists():
            continue
        catalog = read_catalog(source)
        target = LOCALES / f"{code}.yml"
        existing = read_yml(target) if target.exists() else {}
        seeded = {}
        for key, text in english.items():
            translation = catalog.get(to_icu(text))
            if not translation or translation == to_icu(text) or re.search(r"\{\w+,\s*(plural|select)", translation):
                continue
            translated = from_icu(translation)
            if set(re.findall(r"%\{(\w+)\}", translated)) != set(re.findall(r"%\{(\w+)\}", text)):
                continue
            seeded[key] = translated
        merged = {k: existing.get(k, seeded.get(k)) for k in english if k in existing or k in seeded}
        if merged:
            write_yml(target, code, merged)
        print(f"{code}: {len(seeded)} seeded, {len(merged)} in file")


if __name__ == "__main__":
    main()
