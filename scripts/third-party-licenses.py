#!/usr/bin/env python3
"""Write THIRD_PARTY_LICENSES.txt: the licence text of every library in the Mac app.

Run from the repository root after `pnpm install` and `cargo fetch`.
"""
import json
import pathlib
import subprocess

NAMES = ("license", "licence", "copying", "notice", "unlicense")


def run(*cmd):
    return subprocess.run(cmd, check=True, capture_output=True, text=True).stdout


def texts(folder):
    found = [
        p.read_text(errors="replace").strip()
        for p in sorted(pathlib.Path(folder).iterdir())
        if p.is_file() and p.name.lower().startswith(NAMES)
    ]
    return "\n\n".join(found)


packages = []  # (name, licence, text)
tree = run("cargo", "tree", "--locked", "-p", "emayl-client", "-e", "normal", "--prefix", "none",
           "--target", "aarch64-apple-darwin", "-f", "{p}")
used = {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
for pkg in json.loads(run("cargo", "metadata", "--locked", "--format-version", "1"))["packages"]:
    if pkg["source"] and (pkg["name"], "v" + pkg["version"]) in used:
        folder = pathlib.Path(pkg["manifest_path"]).parent
        packages.append((f"{pkg['name']} {pkg['version']}", pkg["license"] or "see text", texts(folder)))
npm = json.loads(run("pnpm", "--filter", "@emayl/client", "licenses", "list", "--prod", "--json"))
for licence, entries in npm.items():
    for e in entries:
        for version, folder in zip(e["versions"], e["paths"]):
            packages.append((f"{e['name']} {version}", licence, texts(folder)))
packages.append(("Inter font", "OFL-1.1", pathlib.Path("LICENSES/Inter-OFL.txt").read_text().strip()))

groups = {}
for name, licence, text in sorted(packages, key=lambda p: p[0].lower()):
    groups.setdefault((licence, text or f"The package ships no licence file. It is published under {licence}."), []).append(name)
out = ["OpenMayl includes the libraries below. Each group shares the licence text under it.\n"]
for (licence, text), names in groups.items():
    out.append("=" * 80 + "\n" + "\n".join(names) + f"\n\nLicence: {licence}\n\n{text}\n")
pathlib.Path("THIRD_PARTY_LICENSES.txt").write_text("\n".join(out))
print(f"{len(packages)} packages, {len(groups)} licence texts")
