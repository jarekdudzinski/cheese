#!/usr/bin/env python3
"""Writes the licence notices of every crate compiled into the cheese binary.

Usage: third-party-licenses.py <target-triple> <output-file>

Reads `cargo metadata` for the target, walks the normal (not build or dev)
dependencies of the `cheese` package, and writes each crate's name, version,
licence expression and the licence files it ships. Run it from the workspace
root.

Licence files are taken from the crate's top folder, plus any text file in
a `fonts/` folder (egui ships its font licences there), and the files named in
BUNDLED_SOURCES for third-party code a crate compiles in. Some crates (egui,
accesskit, ...) declare a licence but ship no licence file for their own
code; for those the standard text of the code's licence is written (MIT when
the expression offers it, else Apache-2.0). A crate with no notice at all
for some part of its licence expression fails the run, so a release never
goes out with a notice missing.
"""

import json
import os
import subprocess
import sys

LICENSE_PREFIXES = ("license", "licence", "copying", "notice", "copyright")
APACHE_TEXT = "/usr/share/common-licenses/Apache-2.0"
# Third-party code a crate compiles in, with its own licence. hidapi's C
# library (macOS) offers three licences; the BSD one is chosen.
BUNDLED_SOURCES = {
    "hidapi": ["etc/hidapi/LICENSE.txt", "etc/hidapi/LICENSE-bsd.txt"],
}

MIT_TEXT = """Copyright (c) {holders}

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE."""


def apache_text(packages):
    """The Apache-2.0 text: the system's copy where there is one (Linux), else
    the full copy that one of the crates ships."""
    paths = [APACHE_TEXT] + [
        os.path.join(os.path.dirname(p["manifest_path"]), "LICENSE-APACHE") for p in packages
    ]
    for path in paths:
        if os.path.isfile(path):
            with open(path, encoding="utf-8", errors="replace") as f:
                text = f.read().rstrip()
            if "Apache License" in text and "END OF TERMS AND CONDITIONS" in text:
                return text
    return None


def standard_text(package, apache):
    """The standard text for the part of a crate's licence expression that
    covers its code (an OR group offering MIT or Apache-2.0), or None."""
    for part in (package.get("license") or "").split(" AND "):
        alternatives = [a.strip(" ()") for a in part.replace("/", " OR ").split(" OR ")]
        if "MIT" in alternatives:
            holders = ", ".join(package.get("authors") or []) or f"the {package['name']} authors"
            return f"MIT (chosen from: {part.strip()})", MIT_TEXT.format(holders=holders)
        if "Apache-2.0" in alternatives and apache:
            return "Apache-2.0", apache
    return None


def licence_files(folder):
    """Licence files a crate ships: (top-level files, files in fonts/)."""
    top = sorted(
        f for f in os.listdir(folder)
        if f.lower().startswith(LICENSE_PREFIXES) and os.path.isfile(os.path.join(folder, f))
    )
    fonts_dir = os.path.join(folder, "fonts")
    fonts = sorted(
        os.path.join("fonts", f) for f in os.listdir(fonts_dir)
        if f.lower().endswith(".txt")
    ) if os.path.isdir(fonts_dir) else []
    return top, fonts


def main() -> int:
    if len(sys.argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    target, out_path = sys.argv[1], sys.argv[2]
    meta = json.loads(
        subprocess.check_output(
            ["cargo", "metadata", "--format-version", "1", "--locked",
             "--filter-platform", target]
        )
    )
    packages = {p["id"]: p for p in meta["packages"]}
    workspace = set(meta["workspace_members"])
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    root = next(i for i in workspace if packages[i]["name"] == "cheese")

    # Normal dependencies only: build scripts and proc macros are not shipped.
    seen, stack = set(), [root]
    while stack:
        node = nodes[stack.pop()]
        for dep in node["deps"]:
            if any(k["kind"] is None for k in dep["dep_kinds"]) and dep["pkg"] not in seen:
                seen.add(dep["pkg"])
                stack.append(dep["pkg"])
    crates = sorted(
        (packages[i] for i in seen - workspace),
        key=lambda p: (p["name"], p["version"]),
    )

    apache = apache_text(crates)
    missing = []
    with open(out_path, "w", encoding="utf-8") as out:
        out.write("Licences of the third-party crates compiled into Cheese\n")
        out.write("=" * 56 + "\n\n")
        out.write(f"{len(crates)} crates. Cheese itself is GPL-3.0-or-later (see LICENSE).\n")
        for p in crates:
            folder = os.path.dirname(p["manifest_path"])
            files, extra = licence_files(folder)
            if p.get("license_file"):
                named = os.path.normpath(p["license_file"])
                if named not in files and os.path.isfile(os.path.join(folder, named)):
                    files.append(named)
            out.write("\n" + "-" * 72 + "\n")
            out.write(f"{p['name']} {p['version']}\n")
            out.write(f"Licence: {p.get('license') or 'see file'}\n")
            if p.get("repository"):
                out.write(f"Source: {p['repository']}\n")
            if not files:
                # No notice for the crate's own code: write the standard one.
                standard = standard_text(p, apache)
                if standard is None and not extra:
                    missing.append(f"{p['name']} {p['version']}")
                elif standard is not None:
                    name, text = standard
                    out.write(f"\n--- {name}: standard text (the crate ships no licence file) ---\n\n{text}\n")
            files += extra + BUNDLED_SOURCES.get(p["name"], [])
            for name in files:
                with open(os.path.join(folder, name), encoding="utf-8", errors="replace") as f:
                    out.write(f"\n--- {name} ---\n\n{f.read().rstrip()}\n")
    if missing:
        print("No licence file in: " + ", ".join(missing), file=sys.stderr)
        return 1
    print(f"Wrote {len(crates)} crates to {out_path}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
