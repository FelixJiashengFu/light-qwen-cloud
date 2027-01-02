"""Write THIRD_PARTY_NOTICES.txt from the packages that Cargo.lock selects.

Run `python tools/notices.py` in the project root after changing dependencies.
`--check` only compares the package list. Needs the crates in Cargo's local
registry, which every build leaves there, and `npm ci --ignore-scripts` in
antigravity/app. Nothing is sent anywhere.
"""
import json
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
NAME = "Light QwenCloud"
APP = ROOT / "antigravity" / "app"
OUT = ROOT / "THIRD_PARTY_NOTICES.txt"
NATIVE = ["x86_64-pc-windows-msvc", "aarch64-apple-darwin", "x86_64-apple-darwin"]
WASM = ["wasm32-unknown-unknown"]
NOTICE = re.compile(r"(licen[cs]e|copying|notice|copyright|(^|[-_.])ofl([-_.]|$))", re.I)
CODE = {".rs", ".py", ".toml", ".json", ".sh", ".html", ".yml", ".ttf", ".otf"}


def cargo(command, manifest, target, *options):
    flag = "--filter-platform" if command == "metadata" else "--target"
    return subprocess.run(
        ["cargo", command, "--locked", "--manifest-path", str(manifest), flag, target, *options],
        check=True, capture_output=True, encoding="utf-8").stdout


def packages(manifest, targets):
    """Normal and build dependencies with the features that are in use."""
    found = {}
    for target in targets:
        data = json.loads(cargo("metadata", manifest, target, "--format-version", "1"))
        known = {(p["name"], p["version"]): p for p in data["packages"]}
        tree = cargo("tree", manifest, target, "-e", "normal,build", "--prefix", "none",
                     "--no-dedupe", "-f", "{p}")
        for line in set(tree.splitlines()):
            name, version = line.split(" ")[:2]
            package = known[name, version.removeprefix("v")]
            if package["source"]:
                found[package["name"], package["version"]] = package
    return found


def page_packages():
    """What the MCP page bundles, and what those packages require."""
    lock = json.loads((APP / "package-lock.json").read_text(encoding="utf-8"))["packages"]
    queue = ["@modelcontextprotocol/ext-apps"]
    found = {}
    while queue:
        name = queue.pop()
        entry = lock.get(f"node_modules/{name}")
        if not entry or name in found or entry.get("optional"):
            continue
        found[name] = entry
        optional = entry.get("peerDependenciesMeta", {})
        queue += entry.get("dependencies", {})
        queue += [n for n in entry.get("peerDependencies", {}) if n not in optional]
    return dict(sorted(found.items()))


def notices(folder):
    for file in sorted(folder.rglob("*")):
        if file.is_file() and NOTICE.search(file.name) and file.suffix not in CODE:
            text = file.read_bytes().decode("utf-8", "replace")
            lines = [line.rstrip() for line in text.replace("\r", "").split("\n")]
            text = "\n".join(lines).strip()
            if text:
                yield file.relative_to(folder).as_posix(), text


def version_key(version):
    return [int(n) if n.isdigit() else 0 for n in re.split(r"[.+-]", version)]


def main():
    found = packages(ROOT / "Cargo.toml", NATIVE)
    for part in ["host", "client"]:
        found |= packages(ROOT / "harness" / part / "Cargo.toml", WASM)
    order = sorted(found, key=lambda k: (k[0], [-n for n in version_key(k[1])]))
    listing = []
    texts = {}
    for key in order:
        package = found[key]
        name = f"{key[0]} {key[1]}"
        url = package["repository"] or f"https://crates.io/crates/{key[0]}"
        listing.append(f"{name}  |  {package['license'] or 'see notice'}  |  {url}")
        folder = pathlib.Path(package["manifest_path"]).parent
        for where, text in notices(folder):
            texts.setdefault(text, []).append(f"{name} ({where})")
    for package, entry in page_packages().items():
        name = f"{package} {entry['version']}"
        url = f"https://www.npmjs.com/package/{package}/v/{entry['version']}"
        listing.append(f"{name}  |  {entry['license']}  |  {url}")
        folder = APP / "node_modules" / package
        if "--check" not in sys.argv and not folder.is_dir():
            sys.exit("Run `npm ci --ignore-scripts` in antigravity/app first.")
        for where, text in notices(folder):
            texts.setdefault(text, []).append(f"{name} ({where})")
    head = f"""{NAME}  |  Third-party notices

Windows x64 and macOS Universal desktop app, MCP server and Harness plugin.
Includes transitive packages in the normal and build dependency trees. Some
build-time components are not linked into the programs. Packages are
unmodified. For the complete source of each Rust package use
https://crates.io/crates/<name>/<version> or the registry and checksums in
the corresponding Cargo.lock. The last packages in the list are part of the
MCP page and come from npm.

Where upstream provides alternative terms the applicable permissive option
may be used. Notices supplied by upstream are grouped by their original text.
"""
    body = [head, "\n".join(listing), ""]
    for text, names in texts.items():
        body += ["=" * 76, "\n".join(names), "", text, ""]
    result = "\n".join(body)
    if "--check" in sys.argv:
        old = OUT.read_text(encoding="utf-8").splitlines()
        missing = [line for line in listing if line not in old]
        sys.exit("Run tools/notices.py again:\n" + "\n".join(missing) if missing else 0)
    OUT.write_text(result, encoding="utf-8", newline="\n")
    print(f"{len(listing)} packages, {len(texts)} notices, {len(result) // 1024} KiB")


main()
