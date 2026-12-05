#!/usr/bin/env python3
"""Build a native plugin, or package CI binaries into reproducible .rgplugin archives."""
from __future__ import annotations
import argparse, hashlib, io, json, os, re, shutil, subprocess, sys, tomllib, zipfile
from pathlib import Path
ROOT = Path(__file__).resolve().parent.parent
PLATFORMS = {"linux": "plugin", "macos": "plugin", "windows": "plugin.exe"}
ZIP_TIME = (2024, 1, 1, 0, 0, 0)

def platform_name() -> str:
    names = {"linux": "linux", "darwin": "macos", "win32": "windows"}
    if sys.platform not in names: raise ValueError(f"unsupported operating system: {sys.platform}")
    return names[sys.platform]

def archive(files: dict[str, bytes]) -> bytes:
    """Create a deterministic ZIP, retaining executable mode for binaries."""
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as zipped:
        for name, data in sorted(files.items()):
            info = zipfile.ZipInfo(name, ZIP_TIME)
            info.create_system = 3
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = (0o100755 if name.startswith("bin/") else 0o100644) << 16
            zipped.writestr(info, data)
    data = buffer.getvalue()
    if len(data) > 64 * 1024 * 1024: raise ValueError("package exceeds the registry's 64 MiB limit")
    return data

def package(root: Path, binaries: Path, platforms: list[str], tag: str | None = None, stage: str | None = None):
    """Validate metadata and package each platform executable separately."""
    manifest = json.loads((root / "plugin.json").read_text(encoding="utf-8"))
    cargo = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    plugin_id, version = manifest.get("id", ""), manifest.get("version", "")
    if not isinstance(plugin_id, str) or not re.fullmatch(r"[a-z][a-z0-9-]{0,63}", plugin_id):
        raise ValueError("plugin id must be 1-64 lowercase letters, digits or hyphens, starting with a letter")
    if not isinstance(version, str) or not re.fullmatch(r"\d+\.\d+\.\d+", version): raise ValueError("version must look like 1.0.0")
    if version != cargo["package"]["version"]: raise ValueError("plugin.json and Cargo.toml versions must match")
    if tag and tag != f"v{version}": raise ValueError(f"release tag must be v{version}")
    if manifest.get("runtime") != "process" or "entry" in manifest or "python" in manifest:
        raise ValueError("a native process plugin must use runtime process without entry or python")
    expected = {key: [f"bin/{key}/{name}"] for key, name in PLATFORMS.items()}
    if manifest.get("run") != expected: raise ValueError("run must name bin/<platform>/plugin (plugin.exe on Windows)")
    if not isinstance(manifest.get("homepage"), str) or not manifest["homepage"].startswith("https://github.com/"):
        raise ValueError("plugin.json homepage must point to the GitHub repository")
    if not platforms or any(key not in PLATFORMS for key in platforms): raise ValueError("unsupported or empty platform list")
    for key in platforms:
        binary = binaries / key / PLATFORMS[key]
        if not binary.is_file() or not binary.stat().st_size: raise ValueError(f"missing or empty {key} executable: {binary}")
    repo = os.environ.get("GITHUB_REPOSITORY", "")
    if not repo:
        match = re.fullmatch(r"https://github\.com/([^/]+/[^/]+)/?", manifest["homepage"])
        if not match: raise ValueError("could not determine repository from plugin.json homepage")
        repo = match[1]
    built = {}
    for key in platforms:
        files = {
            "plugin.json": (json.dumps(manifest | {"run": {key: expected[key]}}, indent=2) + "\n").encode(),
            "LICENSE": (root / "LICENSE").read_bytes(),
            expected[key][0]: (binaries / key / PLATFORMS[key]).read_bytes(),
        }
        built[key] = (files, archive(files))
    dist = root / "dist"
    dist.mkdir(exist_ok=True)
    stage = stage if stage in platforms else platforms[0]
    package_paths, sources = [], {}
    for key, (files, data) in built.items():
        path = dist / f"{plugin_id}-{version}-{key}.rgplugin"
        path.write_bytes(data)
        package_paths.append(path)
        sources[key] = {"url": f"https://github.com/{repo}/releases/download/v{version}/{path.name}",
                        "sha256": hashlib.sha256(data).hexdigest()}
        if key == stage:
            folder = dist / plugin_id
            if (folder / "bin").exists(): shutil.rmtree(folder / "bin")
            for name, content in files.items():
                target = folder / name
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(content)
                if name.startswith("bin/"): target.chmod(0o755)
    entry = {"id": plugin_id, "source": sources, "categories": ["Utilities"]}
    entry_path = dist / f"{plugin_id}.json"
    entry_path.write_text(json.dumps(entry, indent=2) + "\n", encoding="utf-8")
    return package_paths, entry_path

def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binaries", type=Path, help="package linux/, macos/ and windows/ CI artifact folders")
    parser.add_argument("--tag", help="release tag; must match plugin.json version")
    args = parser.parse_args()
    try:
        if args.binaries:
            binaries, platforms = args.binaries, list(PLATFORMS)
        else:
            # Cargo.lock is not committed; resolve dependencies without --locked.
            subprocess.run(["cargo", "build", "--release"], cwd=ROOT, check=True)
            platform = platform_name()
            platforms, binaries = [platform], ROOT / "dist" / ".binaries"
            target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
            if not target.is_absolute(): target = ROOT / target
            destination = binaries / platform / PLATFORMS[platform]
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(target / "release" / PLATFORMS[platform], destination)
        if args.tag and not args.binaries: raise ValueError("release packaging requires --binaries with all three platforms")
        here = platform_name() if sys.platform in ("linux", "darwin", "win32") else None
        package_paths, entry_path = package(ROOT, binaries, platforms, args.tag, here)
        for path in package_paths: print(path)
        print(entry_path)
        return 0
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 1

if __name__ == "__main__": sys.exit(main())
