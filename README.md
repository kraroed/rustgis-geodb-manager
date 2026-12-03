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

Every tool takes the database as a **text path** rather than a `file` parameter. RustGIS
sends `file` parameters as base64 (64 MB cap), which suits neither big databases nor in-place
edits. Because this is a native plugin, it can open the path itself.

Safety: names are validated and quoted before reaching SQL; the geometry and primary-key
columns can never be renamed or dropped; destructive tools need a confirm box ticked and make
a `<file>.bak` copy first (single-file databases only).

## Build and try it

```
cargo build --release
mkdir -p bin/linux && cp target/release/plugin bin/linux/plugin   # or bin/macos, bin/windows/plugin.exe

rustgis-cli run --plugin . --sample --cmd 'plugin:geodb-manager/status'
rustgis-cli run --plugin . --sample \
  --cmd 'gp.run={"tool":"plugin:geodb-manager/inspect","params":{"path":"/path/to/data.gpkg"}}'
```

For a distributable `.rgplugin`, reuse the packaging scripts from
`opengeos/rustgis-rust-process-plugin-template` (per-platform builds, zip layout). Check that
the `run` paths in `plugin.json` match what its packaging produces.

## Status: not compiled yet

This scaffold was written without a Rust toolchain or GDAL, so it has **not been compiled or
run**. Expect a few compiler fixes on the first `cargo build`. Things I could not verify:

- the exact `run` path layout the template packages (see above);
- the tool output shape for tables (only `layers` and `messages` are used);
- whether `ogrinfo -sql "ALTER TABLE ..."` is supported by your driver (it varies; GeoPackage
  does not need it, it uses native SQLite).

## Known limits and next steps

- **Convert goes through GeoJSON**: fine for small/medium layers, loses exact field types,
  and holds the layer in memory. Better: call `ogr2ogr` source to target directly.
- GeoPackage: RustGIS reads files in place, so reload a layer after editing its schema. The
  `gpkg_data_columns` metadata table is not updated on rename/drop.
- Not done yet: DuckDB backend (`duckdb` crate), PostGIS, domains and subtypes,
  relationship classes, feature-level attribute editing, a panel with a catalog view.
