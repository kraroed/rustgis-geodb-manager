# Geodatabase Manager (RustGIS process plugin)

Browse, edit and convert geodatabases from inside RustGIS.

| Format | How it is handled |
|---|---|
| GeoPackage (`.gpkg`) | Schema edits (add, rename, drop field) natively through SQLite, in place. Features are read and written through GDAL. |
| File Geodatabase (`.gdb`), Shapefile, GeoParquet, FlatGeobuf, GeoJSON... | Through GDAL's `ogrinfo` / `ogr2ogr`. Needs GDAL on `PATH` (3.7+ for `ogrinfo -json`, 3.6+ to write `.gdb`). |

It is a **process plugin**: a native program, not sandboxed, for the desktop app and
`rustgis-cli` (not the web app). Permissions requested: `edit`, `files`.

## Tools (Geodatabase tab)

Inspect, Load Layer, Write Layer, Add Field, Rename Field, Drop Field, Convert Layer,
plus a `status` command that reports which backends are available.

Source-file inputs use RustGIS's native **Browse** picker and pass the selected path
directly to this process plugin (no file-content transfer or 64 MB limit). This requires
RustGIS 0.7.0 or newer. File Geodatabase (`.gdb`) datasets are folders; because folder
pickers require a newer RustGIS than 0.10.0, their full folder path remains a separate text
input for now. Output destinations also remain text paths until Save As support is available
in the host version. Layer and field names remain text inputs.

Safety: names are validated and quoted before reaching SQL; the geometry and primary-key
columns can never be renamed or dropped. Drop Field and replace operations require confirmation;
operations that can remove or replace existing data create a recovery copy first. GeoPackages use a
SQLite-consistent snapshot (including committed WAL data); File Geodatabases are copied as
folders; Shapefiles are backed up with their same-stem sidecar files. Backups never overwrite
an earlier copy: subsequent backups use `.bak.1`, `.bak.2`, and so on.

## ArcGIS Style Converter (Styles tab)

The integrated **Convert ArcGIS Style Library** tool imports ArcGIS Pro `.stylx` files and writes:
- RustGIS-native `.rgstyle.json` libraries, preserving each source item's CIM JSON and metadata.
- QGIS style-library XML for common marker, line, and fill symbols, with a conversion report for items that cannot be represented by the basic QGIS mapping.

Choose **both** (default), **RustGIS**, or **QGIS** output and provide an output folder. The converter is read-only against the source library and never overwrites the ArcGIS file. Complex ArcGIS effects, picture markers, 3D symbols, text symbols, and other advanced CIM constructs are retained in the RustGIS document but may need manual recreation in QGIS. Legacy ArcMap `.style` files are not yet supported; this first importer targets ArcGIS Pro `.stylx`.

The RustGIS JSON library is a portable preservation/interchange format in this release; direct application of its symbols to map layers depends on a future RustGIS renderer/style-library API. Embedded image data URLs contained in the original CIM definitions are retained inline in the JSON output, and the document reports the embedded-image count. This preserves source artwork data without claiming that the current RustGIS renderer can display every ArcGIS picture effect.

## Finding GDAL

The plugin looks for GDAL in this order: the folder named in the `GEODB_GDAL_BIN`
environment variable, anything on `PATH`, then well-known install folders (QGIS under
`Program Files` or `/Applications`, OSGeo4W, Homebrew). A GDAL copy whose PROJ database is
broken (a known OSGeo4W problem) is skipped and the next one is tried. The **Backend Status**
command shows which GDAL is in use, or explains what is wrong. The easiest Windows setup is a
standard QGIS install; no `PATH` changes are needed.

## Install from a release

Run `python scripts/package.py` to build and package the current platform locally. A release tag matching `plugin.json` (for example `v0.1.5`) triggers cross-platform CI, package validation, and a GitHub prerelease containing one installable `.rgplugin` per platform plus a registry JSON entry. Each archive contains only its platform executable, `plugin.json`, and `LICENSE`; executable permissions are preserved. The workflow refuses mismatched tags, missing platform binaries, and invalid package layouts. Install the matching archive from RustGIS's Plugin Manager using **Install From File**.

## Build and try it

```
cargo build --release
mkdir -p bin/linux && cp target/release/plugin bin/linux/plugin   # or bin/macos, bin/windows/plugin.exe

rustgis-cli run --plugin . --sample --cmd 'plugin:geodb-manager/status'
rustgis-cli run --plugin . --sample \
  --cmd 'gp.run={"tool":"plugin:geodb-manager/inspect","params":{"path":"/path/to/data.gpkg"}}'
```

For a distributable `.rgplugin`, use `python scripts/package.py`. The package builder validates the manifest and Cargo versions, checks all platform executables, emits deterministic archives, and creates SHA-256 registry metadata.

## Tests

`cargo test` runs unit tests and end-to-end tests that drive the built binary over the plugin
protocol against throwaway GeoPackages. CI runs `cargo test --all-targets` on Linux, macOS and
Windows. Linux and macOS CI install GDAL and set `REQUIRE_GDAL=1`, so missing GDAL fails the job
instead of silently skipping integration tests. The GDAL-backed tests cover GeoPackage writes and
conversion, File Geodatabase reserved-field handling, and Shapefile and FlatGeobuf output. The
File Geodatabase test reproduces the SHAPE/OBJECTID clashes found on real data. Windows CI runs
the platform-independent and native GeoPackage tests; it does not currently require GDAL.

## Status

Builds on Linux, macOS and Windows in CI. GDAL-backed File Geodatabase, Shapefile and
FlatGeobuf conversions are covered by mandatory Linux/macOS CI integration tests. Tested by hand
on Windows with GeoPackage (Inspect, Load, Write, Convert, Add/Rename/Drop Field). Still not
verified: GeoParquet through the GDAL path and QGIS/OSGeo4W/Homebrew GDAL auto-detection on each
operating system. `ogrinfo -sql "ALTER TABLE ..."` support varies by GDAL driver; GeoPackage does
not need it.

## Known limits and next steps

- Convert Layer is a single `ogr2ogr` call, so field types and the source coordinate system
  are kept and large layers are not held in memory. GDAL warnings about type changes are shown
  in the result. Write Layer (from a map layer) still goes through GeoJSON.

- File Geodatabase output: attributes named SHAPE or OBJECTID (any case) are renamed
  `<name>_src`, because the format reserves those names for the geometry and row id. GDAL also warns that Integer64 fields are
  written as Float64 unless the target is ArcGIS Pro 3.2+.
- GeoPackage: RustGIS reads files in place, so reload a layer after editing its schema. The
  `gpkg_data_columns` metadata table is not updated on rename/drop.
- Not done yet: DuckDB backend (`duckdb` crate), PostGIS, domains and subtypes,
  relationship classes, feature-level attribute editing, a panel with a catalog view.
