#!/usr/bin/env python3
"""Generate and verify THIRD-PARTY-NOTICES for lasercube-control (T132).

Checks:
1. Every third-party crate in `cargo metadata --format-version 1 --locked` has a
   declared licence (or known licence_file) and is listed in THIRD-PARTY-NOTICES.
2. THIRD-PARTY-NOTICES includes the LGPL-2.1 notice, source pointers, and full
   LGPL-2.1 text for statically linked vendored libusb (via rusb / libusb1-sys).
3. `cargo tree -e features` contains no `asio` or `asio-sys` feature/crate.
"""

from __future__ import annotations

import argparse
import json
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
NOTICES_PATH = ROOT / "THIRD-PARTY-NOTICES"

HEADER = """THIRD-PARTY LICENCE NOTICES FOR LASERCUBE CONTROL
=================================================

LaserCube Control is distributed under the MIT License.
Source repository: https://github.com/DaveHomeAssist/lasercube-control

STATICALLY LINKED LIBUSB (GNU LGPL-2.1) NOTICE
----------------------------------------------
On macOS and Windows release builds, this application statically links vendored
libusb (via the Rust `rusb` and `libusb1-sys` crates) under the GNU Lesser
General Public License, version 2.1 (LGPL-2.1).

- Upstream libusb source: https://github.com/libusb/libusb
- Rust bindings / vendored crate: https://crates.io/crates/libusb1-sys
- Application source and build instructions (for relinking with a modified
  libusb): https://github.com/DaveHomeAssist/lasercube-control

The full text of the GNU Lesser General Public License v2.1 is included at the
end of this file.

DEPENDENCIES
------------
"""

# Regex matching one dependency row in THIRD-PARTY-NOTICES:
#   - crate-name 1.2.3 | MIT OR Apache-2.0 | https://...
ROW_RE = re.compile(r"^- ([A-Za-z0-9_-]+) ([^ ]+) \| (.+?)(?: \| .*)?$")


def run_cmd(args: list[str], cwd: pathlib.Path) -> str:
    proc = subprocess.run(
        args,
        cwd=str(cwd),
        check=False,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    if proc.returncode != 0:
        sys.stderr.write(f"Command failed ({proc.returncode}): {' '.join(args)}\n")
        if proc.stderr:
            sys.stderr.write(proc.stderr + "\n")
        sys.exit(1)
    return proc.stdout


def load_third_party_crates(repo: pathlib.Path) -> tuple[list[dict], pathlib.Path | None]:
    raw = run_cmd(["cargo", "metadata", "--format-version", "1", "--locked"], repo)
    meta = json.loads(raw)
    workspace_ids = set(meta.get("workspace_members", []))
    packages = []
    libusb_copying: pathlib.Path | None = None

    for pkg in meta.get("packages", []):
        if pkg.get("id") in workspace_ids:
            continue
        name = pkg["name"]
        version = pkg["version"]
        lic = pkg.get("license")
        lic_file = pkg.get("license_file")
        if not lic and lic_file:
            lic = f"See {lic_file}"
        repo_url = pkg.get("repository") or pkg.get("homepage") or ""
        packages.append(
            {
                "name": name,
                "version": version,
                "license": lic or "",
                "repository": repo_url,
            }
        )
        if name == "libusb1-sys":
            manifest = pathlib.Path(pkg["manifest_path"])
            candidate = manifest.parent / "libusb" / "COPYING"
            if candidate.is_file():
                libusb_copying = candidate

    # Deduplicate by (name, version) and sort deterministically.
    seen: set[tuple[str, str]] = set()
    unique: list[dict] = []
    for p in sorted(packages, key=lambda x: (x["name"].lower(), x["version"])):
        key = (p["name"], p["version"])
        if key not in seen:
            seen.add(key)
            unique.append(p)
    return unique, libusb_copying


def check_no_asio(repo: pathlib.Path) -> list[str]:
    tree = run_cmd(["cargo", "tree", "-e", "features"], repo)
    errors: list[str] = []
    for line in tree.splitlines():
        low = line.lower()
        if re.search(r"\basio(-sys)?\b", low):
            errors.append(f"Disallowed ASIO dependency/feature found in cargo tree: {line.strip()}")
    return errors


def generate_notices(repo: pathlib.Path) -> str:
    crates, libusb_copying = load_third_party_crates(repo)
    missing_lic = [c for c in crates if not c["license"]]
    if missing_lic:
        names = ", ".join(f"{c['name']} {c['version']}" for c in missing_lic)
        sys.stderr.write(f"ERROR: Crates missing license metadata: {names}\n")
        sys.exit(1)

    if libusb_copying is None:
        sys.stderr.write("ERROR: Could not locate vendored libusb/COPYING in libusb1-sys.\n")
        sys.exit(1)

    lgpl_text = libusb_copying.read_text(encoding="utf-8").strip()

    lines = [HEADER.rstrip(), ""]
    for c in crates:
        row = f"- {c['name']} {c['version']} | {c['license']}"
        if c["repository"]:
            row += f" | {c['repository']}"
        lines.append(row)

    lines.append("")
    lines.append("GNU LESSER GENERAL PUBLIC LICENSE VERSION 2.1 (LIBUSB)")
    lines.append("======================================================")
    lines.append("")
    lines.append(lgpl_text)
    lines.append("")
    return "\n".join(lines)


def check_notices(repo: pathlib.Path) -> int:
    errors: list[str] = []

    errors.extend(check_no_asio(repo))

    if not NOTICES_PATH.is_file():
        errors.append(f"Missing {NOTICES_PATH.name} at repo root.")
    else:
        text = NOTICES_PATH.read_text(encoding="utf-8")
        for required in (
            "LGPL-2.1",
            "https://github.com/libusb/libusb",
            "GNU LESSER GENERAL PUBLIC LICENSE",
            "Version 2.1, February 1999",
        ):
            if required not in text:
                errors.append(f"{NOTICES_PATH.name} is missing required text: {required!r}")

        recorded: dict[tuple[str, str], str] = {}
        for line in text.splitlines():
            m = ROW_RE.match(line.strip())
            if m:
                recorded[(m.group(1), m.group(2))] = m.group(3).strip()

        crates, _ = load_third_party_crates(repo)
        for c in crates:
            key = (c["name"], c["version"])
            if not c["license"]:
                errors.append(f"Dependency {c['name']} {c['version']} has no declared license in Cargo metadata.")
                continue
            if key not in recorded:
                errors.append(
                    f"Dependency {c['name']} {c['version']} ({c['license']}) is missing from {NOTICES_PATH.name}. "
                    "Re-run: python3 -I tools/licenses/check_notices.py --generate"
                )
            elif recorded[key] != c["license"]:
                errors.append(
                    f"License mismatch for {c['name']} {c['version']}: "
                    f"notices has {recorded[key]!r}, Cargo metadata has {c['license']!r}."
                )

    if errors:
        for e in errors:
            sys.stderr.write(f"ERROR: {e}\n")
        return 1

    print(f"OK: {NOTICES_PATH.name} covers all dependencies, includes LGPL-2.1 for libusb, and cargo tree has no asio.")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Generate or verify THIRD-PARTY-NOTICES.")
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--generate", action="store_true", help="Write THIRD-PARTY-NOTICES from cargo metadata")
    group.add_argument("--check", action="store_true", help="Verify THIRD-PARTY-NOTICES and cargo tree")
    args = parser.parse_args()

    if args.generate:
        content = generate_notices(ROOT)
        NOTICES_PATH.write_text(content, encoding="utf-8")
        print(f"Wrote {NOTICES_PATH} ({len(content)} bytes)")
        return check_notices(ROOT)
    return check_notices(ROOT)


if __name__ == "__main__":
    raise SystemExit(main())
