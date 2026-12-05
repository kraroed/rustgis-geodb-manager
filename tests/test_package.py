"""Release archive layout, reproducibility, and metadata validation."""
import importlib.util, json, re, tempfile, unittest, zipfile, io
from pathlib import Path
ROOT = Path(__file__).resolve().parent.parent
SPEC = importlib.util.spec_from_file_location("package", ROOT / "scripts/package.py")
PACKAGE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(PACKAGE)

class PackageTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        for name in ("plugin.json", "Cargo.toml", "LICENSE"):
            (self.root / name).write_bytes((ROOT / name).read_bytes())
        manifest_path = self.root / "plugin.json"
        manifest = json.loads(manifest_path.read_text())
        manifest.update(id="my-plugin", version="0.1.0")
        manifest_path.write_text(json.dumps(manifest))
        cargo = self.root / "Cargo.toml"
        cargo.write_text(cargo.read_text().replace('version = "0.1.5"', 'version = "0.1.0"', 1))
        self.binaries = self.root / "binaries"
        for platform, executable in PACKAGE.PLATFORMS.items():
            path = self.binaries / platform / executable
            path.parent.mkdir(parents=True)
            path.write_bytes(f"binary:{platform}".encode())

    def test_reproducible_archives_and_platform_manifest(self):
        archives, entry = PACKAGE.package(self.root, self.binaries, list(PACKAGE.PLATFORMS), "v0.1.0")
        first = [path.read_bytes() for path in archives]
        PACKAGE.package(self.root, self.binaries, list(PACKAGE.PLATFORMS), "v0.1.0")
        self.assertEqual(first, [path.read_bytes() for path in archives])
        registry = json.loads(entry.read_text())
        self.assertEqual(set(registry["source"]), set(PACKAGE.PLATFORMS))
        for platform, path in zip(PACKAGE.PLATFORMS, archives):
            self.assertEqual(registry["source"][platform]["sha256"], PACKAGE.hashlib.sha256(path.read_bytes()).hexdigest())
            with zipfile.ZipFile(path) as archive:
                binary = f"bin/{platform}/{PACKAGE.PLATFORMS[platform]}"
                self.assertEqual(sorted(archive.namelist()), sorted(["LICENSE", "plugin.json", binary]))
                self.assertEqual(json.loads(archive.read("plugin.json"))["run"], {platform: [binary]})
                self.assertEqual(archive.getinfo(binary).external_attr >> 16, 0o100755)

    def test_missing_binary_fails_before_writing(self):
        (self.binaries / "windows/plugin.exe").unlink()
        with self.assertRaisesRegex(ValueError, "missing or empty windows"):
            PACKAGE.package(self.root, self.binaries, list(PACKAGE.PLATFORMS))
        self.assertFalse((self.root / "dist").exists())

    def test_tag_and_versions_are_checked(self):
        with self.assertRaisesRegex(ValueError, "release tag"):
            PACKAGE.package(self.root, self.binaries, ["linux"], "v9.9.9")
        cargo = self.root / "Cargo.toml"
        cargo.write_text(cargo.read_text().replace('version = "0.1.0"', 'version = "0.2.0"'))
        with self.assertRaisesRegex(ValueError, "versions must match"):
            PACKAGE.package(self.root, self.binaries, ["linux"])

    def test_archive_marks_executable(self):
        with zipfile.ZipFile(io.BytesIO(PACKAGE.archive({"bin/linux/plugin": b"x", "LICENSE": b"y"}))) as archive:
            self.assertEqual(archive.getinfo("bin/linux/plugin").external_attr >> 16, 0o100755)
            self.assertEqual(archive.getinfo("LICENSE").external_attr >> 16, 0o100644)

if __name__ == "__main__": unittest.main()
, 'version = "0.1.0"', cargo.read_text(), count=1))
        self.binaries = self.root / "binaries"
        for platform, executable in PACKAGE.PLATFORMS.items():
            path = self.binaries / platform / executable
            path.parent.mkdir(parents=True)
            path.write_bytes(f"binary:{platform}".encode())

    def test_reproducible_archives_and_platform_manifest(self):
        archives, entry = PACKAGE.package(self.root, self.binaries, list(PACKAGE.PLATFORMS), "v0.1.0")
        first = [path.read_bytes() for path in archives]
        PACKAGE.package(self.root, self.binaries, list(PACKAGE.PLATFORMS), "v0.1.0")
        self.assertEqual(first, [path.read_bytes() for path in archives])
        registry = json.loads(entry.read_text())
        self.assertEqual(set(registry["source"]), set(PACKAGE.PLATFORMS))
        for platform, path in zip(PACKAGE.PLATFORMS, archives):
            self.assertEqual(registry["source"][platform]["sha256"], PACKAGE.hashlib.sha256(path.read_bytes()).hexdigest())
            with zipfile.ZipFile(path) as archive:
                binary = f"bin/{platform}/{PACKAGE.PLATFORMS[platform]}"
                self.assertEqual(sorted(archive.namelist()), sorted(["LICENSE", "plugin.json", binary]))
                self.assertEqual(json.loads(archive.read("plugin.json"))["run"], {platform: [binary]})
                self.assertEqual(archive.getinfo(binary).external_attr >> 16, 0o100755)

    def test_missing_binary_fails_before_writing(self):
        (self.binaries / "windows/plugin.exe").unlink()
        with self.assertRaisesRegex(ValueError, "missing or empty windows"):
            PACKAGE.package(self.root, self.binaries, list(PACKAGE.PLATFORMS))
        self.assertFalse((self.root / "dist").exists())

    def test_tag_and_versions_are_checked(self):
        with self.assertRaisesRegex(ValueError, "release tag"):
            PACKAGE.package(self.root, self.binaries, ["linux"], "v9.9.9")
        cargo = self.root / "Cargo.toml"
        cargo.write_text(cargo.read_text().replace('version = "0.1.0"', 'version = "0.2.0"'))
        with self.assertRaisesRegex(ValueError, "versions must match"):
            PACKAGE.package(self.root, self.binaries, ["linux"])

    def test_archive_marks_executable(self):
        with zipfile.ZipFile(io.BytesIO(PACKAGE.archive({"bin/linux/plugin": b"x", "LICENSE": b"y"}))) as archive:
            self.assertEqual(archive.getinfo("bin/linux/plugin").external_attr >> 16, 0o100755)
            self.assertEqual(archive.getinfo("LICENSE").external_attr >> 16, 0o100644)

if __name__ == "__main__": unittest.main()
