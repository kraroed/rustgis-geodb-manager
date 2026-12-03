#!/usr/bin/env bash
# Recreates the geodb-manager project in the current directory.
set -e
mkdir -p '.github/workflows'
cat > '.github/workflows/build.yml' <<'__GEODB_EOF__'
name: build

on:
  push:
  pull_request:
  workflow_dispatch:

jobs:
  build:
    strategy:
      fail-fast: false
      matrix:
        include:
          - { os: ubuntu-latest,  dir: linux,   bin: plugin }
          - { os: macos-latest,   dir: macos,   bin: plugin }
          - { os: windows-latest, dir: windows, bin: plugin.exe }
    runs-on: ${{ matrix.os }}
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - uses: Swatinem/rust-cache@v2
      - name: Build
        run: cargo build --release
      - name: Assemble plugin folder
        shell: bash
        run: |
          mkdir -p dist/geodb-manager/bin/${{ matrix.dir }}
          cp plugin.json README.md dist/geodb-manager/
          cp target/release/${{ matrix.bin }} dist/geodb-manager/bin/${{ matrix.dir }}/
      - uses: actions/upload-artifact@v4
        with:
          name: geodb-manager-${{ matrix.dir }}
          path: dist/geodb-manager
__GEODB_EOF__
cat > '.gitignore' <<'__GEODB_EOF__'
/target
/dist
__GEODB_EOF__
cat > 'Cargo.toml' <<'__GEODB_EOF__'
[package]
name = "rustgis-geodb-manager"
version = "0.1.0"
edition = "2021"
description = "Geodatabase manager/editor process plugin for RustGIS"
license = "MIT"

# The process-plugin packaging expects the executable to be called `plugin`.
[[bin]]
name = "plugin"
path = "src/main.rs"

[dependencies]
anyhow = "1"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
tempfile = "3"
rusqlite = { version = "0.32", features = ["bundled"] }

[profile.release]
lto = true
strip = true
__GEODB_EOF__
cat > 'LICENSE' <<'__GEODB_EOF__'
MIT License

Copyright (c) 2026 kraroed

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
SOFTWARE.
__GEODB_EOF__
cat > 'README.md' <<'__GEODB_EOF__'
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
__GEODB_EOF__
cat > 'plugin.json' <<'__GEODB_EOF__'
{
  "id": "geodb-manager",
  "name": "Geodatabase Manager",
  "version": "0.1.0",
  "description": "Browse, edit and convert geodatabases: GeoPackage natively, and every other GDAL format (File Geodatabase, Shapefile, GeoParquet, FlatGeobuf...) through GDAL.",
  "author": "kraroed",
  "license": "MIT",
  "abi": 1,
  "minRustgisVersion": "0.3.0",
  "runtime": "process",
  "run": {
    "windows": ["bin/windows/plugin.exe"],
    "macos": ["bin/macos/plugin"],
    "linux": ["bin/linux/plugin"]
  },
  "permissions": ["edit", "files"],
  "commands": [
    { "id": "status", "label": "Backend\nStatus", "help": "Show which geodatabase backends are available." }
  ],
  "tools": [
    {
      "id": "inspect", "name": "Inspect Geodatabase", "toolbox": "Geodatabase",
      "summary": "Lists the layers, tables and fields of a geodatabase.",
      "params": [
        { "name": "path", "label": "Geodatabase path (file or folder)", "kind": "text", "required": true }
      ]
    },
    {
      "id": "load-layer", "name": "Load Layer from Geodatabase", "toolbox": "Geodatabase",
      "summary": "Reads one layer into the map.",
      "params": [
        { "name": "path", "label": "Geodatabase path", "kind": "text", "required": true },
        { "name": "layer", "label": "Layer or table name", "kind": "text", "required": true }
      ]
    },
    {
      "id": "write-layer", "name": "Write Layer to Geodatabase", "toolbox": "Geodatabase",
      "summary": "Writes a map layer (selected features only, if a selection exists) into a geodatabase.",
      "params": [
        { "name": "input", "label": "Layer to write", "kind": "vectorLayer", "required": true },
        { "name": "path", "label": "Geodatabase path", "kind": "text", "required": true },
        { "name": "table", "label": "Target layer name", "kind": "text", "required": true },
        { "name": "mode", "label": "If the target exists", "kind": "choice", "choices": ["create", "append", "replace"], "default": "create" },
        { "name": "confirm", "label": "Confirm replace (a .bak copy is made first)", "kind": "bool", "default": false }
      ]
    },
    {
      "id": "add-field", "name": "Add Field", "toolbox": "Geodatabase",
      "summary": "Adds a field to a table.",
      "params": [
        { "name": "path", "label": "Geodatabase path", "kind": "text", "required": true },
        { "name": "table", "label": "Layer or table", "kind": "text", "required": true },
        { "name": "field", "label": "New field name", "kind": "text", "required": true },
        { "name": "type", "label": "Type", "kind": "choice", "choices": ["text", "integer", "real"], "default": "text" }
      ]
    },
    {
      "id": "rename-field", "name": "Rename Field", "toolbox": "Geodatabase",
      "summary": "Renames a field (never the geometry or key column).",
      "params": [
        { "name": "path", "label": "Geodatabase path", "kind": "text", "required": true },
        { "name": "table", "label": "Layer or table", "kind": "text", "required": true },
        { "name": "field", "label": "Field", "kind": "text", "required": true },
        { "name": "new_name", "label": "New name", "kind": "text", "required": true }
      ]
    },
    {
      "id": "drop-field", "name": "Drop Field", "toolbox": "Geodatabase",
      "summary": "Deletes a field (never the geometry or key column).",
      "params": [
        { "name": "path", "label": "Geodatabase path", "kind": "text", "required": true },
        { "name": "table", "label": "Layer or table", "kind": "text", "required": true },
        { "name": "field", "label": "Field", "kind": "text", "required": true },
        { "name": "confirm", "label": "Confirm delete (a .bak copy is made first)", "kind": "bool", "default": false }
      ]
    },
    {
      "id": "convert", "name": "Convert Layer", "toolbox": "Geodatabase",
      "summary": "Copies a layer from one geodatabase or format to another.",
      "params": [
        { "name": "path", "label": "Source path", "kind": "text", "required": true },
        { "name": "layer", "label": "Source layer", "kind": "text", "required": true },
        { "name": "out_path", "label": "Target path (.gpkg, .shp, .gdb, .fgb, .parquet, .geojson)", "kind": "text", "required": true },
        { "name": "out_table", "label": "Target layer name (blank = same)", "kind": "text", "required": false },
        { "name": "mode", "label": "If the target exists", "kind": "choice", "choices": ["create", "append", "replace"], "default": "create" },
        { "name": "confirm", "label": "Confirm replace (a .bak copy is made first)", "kind": "bool", "default": false }
      ]
    }
  ],
  "tab": {
    "label": "Geodatabase",
    "groups": [
      { "label": "Browse", "items": ["tool:inspect", "tool:load-layer"] },
      { "label": "Edit", "items": ["tool:write-layer", "tool:add-field", "tool:rename-field", "tool:drop-field"] },
      { "label": "Convert", "items": ["tool:convert"] },
      { "label": "Plugin", "items": ["status"] }
    ]
  }
}
__GEODB_EOF__
mkdir -p 'src/backend'
cat > 'src/backend/gdal_cli.rs' <<'__GEODB_EOF__'
//! Generic backend: shells out to GDAL's `ogrinfo` and `ogr2ogr`, which gives access to
//! every format GDAL reads (File Geodatabase, Shapefile, GeoParquet, FlatGeobuf, DXF...).
//! Needs GDAL 3.7+ for `ogrinfo -json`, and 3.6+ to write File Geodatabase (OpenFileGDB).

use super::{quote_ident, Backend, FieldInfo, FieldType, LayerInfo, WriteMode};
use anyhow::{anyhow, bail, Result};
use serde_json::Value;
use std::path::Path;
use std::process::Command;

#[derive(Default, Clone, Copy)]
pub struct GdalCli;

/// GDAL's version line, or `None` when ogrinfo is not on PATH.
pub fn available() -> Option<String> {
    let out = Command::new("ogrinfo").arg("--version").output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn run(cmd: &mut Command) -> Result<Vec<u8>> {
    let out = cmd
        .output()
        .map_err(|e| anyhow!("could not run GDAL ({e}); is it installed and on PATH?"))?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(out.stdout)
}

fn driver_for(path: &Path) -> Result<&'static str> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    Ok(match ext.as_str() {
        "gpkg" => "GPKG",
        "shp" => "ESRI Shapefile",
        "gdb" => "OpenFileGDB",
        "fgb" => "FlatGeobuf",
        "parquet" => "Parquet",
        "geojson" | "json" => "GeoJSON",
        other => bail!("writing '.{other}' is not supported yet"),
    })
}

impl GdalCli {
    fn sql(&self, path: &Path, statement: &str) -> Result<()> {
        run(Command::new("ogrinfo").arg("-update").arg(path).arg("-sql").arg(statement))?;
        Ok(())
    }
}

impl Backend for GdalCli {
    fn name(&self) -> &'static str {
        "GDAL"
    }

    fn list_layers(&self, path: &Path) -> Result<Vec<LayerInfo>> {
        let out = run(Command::new("ogrinfo").args(["-json", "-so", "-al"]).arg(path))?;
        let v: Value = serde_json::from_slice(&out)?;
        let layers = v["layers"].as_array().cloned().unwrap_or_default();
        Ok(layers
            .iter()
            .map(|l| LayerInfo {
                name: l["name"].as_str().unwrap_or("").to_string(),
                geometry: l["geometryFields"][0]["type"].as_str().map(String::from),
                features: l["featureCount"].as_u64(),
                fields: l["fields"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|f| FieldInfo {
                                name: f["name"].as_str().unwrap_or("").to_string(),
                                ty: f["type"].as_str().unwrap_or("").to_string(),
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            })
            .collect())
    }

    fn load_geojson(&self, path: &Path, layer: &str) -> Result<Value> {
        let out = run(Command::new("ogr2ogr")
            .args(["-f", "GeoJSON", "-t_srs", "EPSG:4326", "/vsistdout/"])
            .arg(path)
            .arg(layer))?;
        Ok(serde_json::from_slice(&out)?)
    }

    fn write_geojson(&self, path: &Path, table: &str, fc: &Value, mode: WriteMode) -> Result<usize> {
        let driver = driver_for(path)?;
        let tmp = tempfile::Builder::new().suffix(".geojson").tempfile()?;
        serde_json::to_writer(tmp.as_file(), fc)?;

        let mut cmd = Command::new("ogr2ogr");
        cmd.args(["-f", driver]);
        if path.exists() {
            cmd.arg("-update");
        }
        match mode {
            WriteMode::Append => {
                cmd.arg("-append");
            }
            WriteMode::Replace => {
                cmd.arg("-overwrite");
            }
            WriteMode::Create => {} // ogr2ogr refuses if the layer already exists
        }
        cmd.arg("-nln").arg(table).arg(path).arg(tmp.path());
        run(&mut cmd)?;
        Ok(fc.get("features").and_then(Value::as_array).map_or(0, Vec::len))
    }

    fn add_field(&self, path: &Path, table: &str, field: &str, ty: FieldType) -> Result<()> {
        let t = match ty {
            FieldType::Text => "character(255)",
            FieldType::Integer => "integer",
            FieldType::Real => "float",
        };
        self.sql(path, &format!("ALTER TABLE {} ADD COLUMN {} {t}", quote_ident(table), quote_ident(field)))
    }

    fn rename_field(&self, path: &Path, table: &str, field: &str, new_name: &str) -> Result<()> {
        self.sql(
            path,
            &format!(
                "ALTER TABLE {} RENAME COLUMN {} TO {}",
                quote_ident(table),
                quote_ident(field),
                quote_ident(new_name)
            ),
        )
    }

    fn drop_field(&self, path: &Path, table: &str, field: &str) -> Result<()> {
        self.sql(path, &format!("ALTER TABLE {} DROP COLUMN {}", quote_ident(table), quote_ident(field)))
    }
}
__GEODB_EOF__
mkdir -p 'src/backend'
cat > 'src/backend/gpkg.rs' <<'__GEODB_EOF__'
//! GeoPackage backend: schema work is done natively with SQLite (in place, fast);
//! reading and writing features is delegated to GDAL, which handles the geometry blobs.

use super::{gdal_cli::GdalCli, quote_ident, Backend, FieldInfo, FieldType, LayerInfo, WriteMode};
use anyhow::{bail, Result};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

#[derive(Default)]
pub struct GeoPackage {
    gdal: GdalCli,
}

struct Col {
    name: String,
    ty: String,
    pk: bool,
}

fn open(path: &Path, write: bool) -> Result<Connection> {
    let base = if write { OpenFlags::SQLITE_OPEN_READ_WRITE } else { OpenFlags::SQLITE_OPEN_READ_ONLY };
    let c = Connection::open_with_flags(path, base | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    // RustGIS may have the file open too; wait briefly for its lock instead of failing.
    c.busy_timeout(Duration::from_secs(5))?;
    Ok(c)
}

fn columns(c: &Connection, table: &str) -> Result<Vec<Col>> {
    let mut stmt = c.prepare(&format!("PRAGMA table_info({})", quote_ident(table)))?;
    let rows = stmt.query_map([], |r| {
        Ok(Col { name: r.get(1)?, ty: r.get(2)?, pk: r.get::<_, i64>(5)? > 0 })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

fn require_table(c: &Connection, table: &str) -> Result<()> {
    let found: Option<i64> = c
        .query_row("SELECT 1 FROM gpkg_contents WHERE table_name = ?1", [table], |r| r.get(0))
        .optional()?;
    if found.is_none() {
        bail!("'{table}' is not a layer or table of this GeoPackage");
    }
    Ok(())
}

fn geometry_column(c: &Connection, table: &str) -> Result<Option<String>> {
    Ok(c.query_row(
        "SELECT column_name FROM gpkg_geometry_columns WHERE table_name = ?1",
        [table],
        |r| r.get(0),
    )
    .optional()?)
}

/// Finds an editable column: refuses the geometry column and the primary key.
fn editable(c: &Connection, table: &str, field: &str) -> Result<String> {
    require_table(c, table)?;
    let col = columns(c, table)?
        .into_iter()
        .find(|col| col.name.eq_ignore_ascii_case(field))
        .ok_or_else(|| anyhow::anyhow!("no field '{field}' in {table}"))?;
    if col.pk {
        bail!("'{}' is the primary key and cannot be changed", col.name);
    }
    if geometry_column(c, table)?.is_some_and(|g| g.eq_ignore_ascii_case(&col.name)) {
        bail!("'{}' is the geometry column and cannot be changed", col.name);
    }
    Ok(col.name)
}

impl Backend for GeoPackage {
    fn name(&self) -> &'static str {
        "GeoPackage (native)"
    }

    fn list_layers(&self, path: &Path) -> Result<Vec<LayerInfo>> {
        let c = open(path, false)?;
        let mut stmt = c.prepare(
            "SELECT table_name, data_type FROM gpkg_contents \
             WHERE data_type IN ('features','attributes') ORDER BY table_name",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut tables = Vec::new();
        for r in rows {
            tables.push(r?);
        }
        let mut out = Vec::new();
        for (name, kind) in tables {
            let geometry = if kind == "features" {
                c.query_row(
                    "SELECT geometry_type_name FROM gpkg_geometry_columns WHERE table_name = ?1",
                    [&name],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            } else {
                None
            };
            let count: i64 =
                c.query_row(&format!("SELECT COUNT(*) FROM {}", quote_ident(&name)), [], |r| r.get(0))?;
            let fields = columns(&c, &name)?
                .into_iter()
                .map(|col| FieldInfo { name: col.name, ty: col.ty })
                .collect();
            out.push(LayerInfo { name, geometry, features: Some(count as u64), fields });
        }
        Ok(out)
    }

    fn load_geojson(&self, path: &Path, layer: &str) -> Result<Value> {
        self.gdal.load_geojson(path, layer)
    }

    fn write_geojson(&self, path: &Path, table: &str, fc: &Value, mode: WriteMode) -> Result<usize> {
        self.gdal.write_geojson(path, table, fc, mode)
    }

    fn add_field(&self, path: &Path, table: &str, field: &str, ty: FieldType) -> Result<()> {
        let c = open(path, true)?;
        require_table(&c, table)?;
        if columns(&c, table)?.iter().any(|col| col.name.eq_ignore_ascii_case(field)) {
            bail!("{table} already has a field '{field}'");
        }
        let sql_type = match ty {
            FieldType::Text => "TEXT",
            FieldType::Integer => "INTEGER",
            FieldType::Real => "REAL",
        };
        c.execute(
            &format!("ALTER TABLE {} ADD COLUMN {} {sql_type}", quote_ident(table), quote_ident(field)),
            [],
        )?;
        Ok(())
    }

    fn rename_field(&self, path: &Path, table: &str, field: &str, new_name: &str) -> Result<()> {
        let c = open(path, true)?;
        let current = editable(&c, table, field)?;
        if columns(&c, table)?.iter().any(|col| col.name.eq_ignore_ascii_case(new_name)) {
            bail!("{table} already has a field '{new_name}'");
        }
        c.execute(
            &format!(
                "ALTER TABLE {} RENAME COLUMN {} TO {}",
                quote_ident(table),
                quote_ident(&current),
                quote_ident(new_name)
            ),
            [],
        )?;
        Ok(())
    }

    fn drop_field(&self, path: &Path, table: &str, field: &str) -> Result<()> {
        let c = open(path, true)?;
        let current = editable(&c, table, field)?;
        c.execute(
            &format!("ALTER TABLE {} DROP COLUMN {}", quote_ident(table), quote_ident(&current)),
            [],
        )?;
        Ok(())
    }
}
__GEODB_EOF__
mkdir -p 'src/backend'
cat > 'src/backend/mod.rs' <<'__GEODB_EOF__'
//! One trait, several backends. GeoPackage is edited natively through SQLite; every other
//! format goes through the GDAL command-line tools. Add a backend (DuckDB, PostGIS...) by
//! implementing `Backend` and choosing it in `open`.

use anyhow::{bail, Result};
use serde_json::Value;
use std::path::Path;

pub mod gdal_cli;
pub mod gpkg;

#[derive(Debug, Clone)]
pub struct FieldInfo {
    pub name: String,
    pub ty: String,
}

#[derive(Debug, Clone)]
pub struct LayerInfo {
    pub name: String,
    pub geometry: Option<String>,
    pub features: Option<u64>,
    pub fields: Vec<FieldInfo>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldType {
    Text,
    Integer,
    Real,
}

impl FieldType {
    pub fn parse(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "text" => Ok(Self::Text),
            "integer" => Ok(Self::Integer),
            "real" => Ok(Self::Real),
            other => bail!("unknown field type '{other}' (use text, integer or real)"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteMode {
    Create,
    Append,
    Replace,
}

impl WriteMode {
    pub fn parse(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "create" => Ok(Self::Create),
            "append" => Ok(Self::Append),
            "replace" => Ok(Self::Replace),
            other => bail!("unknown mode '{other}' (use create, append or replace)"),
        }
    }
}

pub trait Backend {
    fn name(&self) -> &'static str;
    fn list_layers(&self, path: &Path) -> Result<Vec<LayerInfo>>;
    /// The layer as a GeoJSON FeatureCollection in EPSG:4326.
    fn load_geojson(&self, path: &Path, layer: &str) -> Result<Value>;
    /// Writes a FeatureCollection; returns the number of features written.
    fn write_geojson(&self, path: &Path, table: &str, fc: &Value, mode: WriteMode) -> Result<usize>;
    fn add_field(&self, path: &Path, table: &str, field: &str, ty: FieldType) -> Result<()>;
    fn rename_field(&self, path: &Path, table: &str, field: &str, new_name: &str) -> Result<()>;
    fn drop_field(&self, path: &Path, table: &str, field: &str) -> Result<()>;
}

/// Picks the backend for a path.
pub fn open(path: &Path) -> Box<dyn Backend> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "gpkg" => Box::new(gpkg::GeoPackage::default()),
        _ => Box::new(gdal_cli::GdalCli),
    }
}

/// Names reach SQL text, so reject anything odd and always quote with `quote_ident`.
pub fn validate_name(kind: &str, name: &str) -> Result<()> {
    if name.trim().is_empty() || name.chars().any(char::is_control) {
        bail!("invalid {kind} name");
    }
    Ok(())
}

pub fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}
__GEODB_EOF__
mkdir -p 'src'
cat > 'src/main.rs' <<'__GEODB_EOF__'
//! Geodatabase Manager: a RustGIS process plugin.

mod backend;
mod protocol;
mod tools;

use anyhow::anyhow;
use std::panic::{catch_unwind, AssertUnwindSafe};

fn main() {
    let result = match protocol::read_request() {
        Err(e) => Err(e),
        Ok(req) if req.abi != 1 => Err(anyhow!("this plugin speaks ABI 1, RustGIS sent {}", req.abi)),
        Ok(req) => catch_unwind(AssertUnwindSafe(|| tools::dispatch(&req)))
            .unwrap_or_else(|_| Err(anyhow!("the plugin hit an internal error"))),
    };
    protocol::finish(result);
}
__GEODB_EOF__
mkdir -p 'src'
cat > 'src/protocol.rs' <<'__GEODB_EOF__'
//! The RustGIS process-plugin protocol (ABI 1): one JSON object per line on
//! stdin/stdout. Nothing else may be written to stdout - use eprintln! for debugging.

use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};

#[derive(Debug, Deserialize)]
pub struct Request {
    #[serde(default = "one")]
    pub abi: u32,
    pub kind: String,
    pub id: String,
    #[serde(default)]
    pub params: Value,
    /// Tools only: each layer parameter's FeatureCollection, by layer name.
    #[serde(default)]
    pub layers: HashMap<String, Value>,
    #[serde(default)]
    pub lang: String,
}

fn one() -> u32 {
    1
}

impl Request {
    /// A required, non-empty text parameter.
    pub fn text(&self, name: &str) -> Result<String> {
        match self.params.get(name).and_then(Value::as_str).map(str::trim) {
            Some(s) if !s.is_empty() => Ok(s.to_string()),
            _ => bail!("missing parameter '{name}'"),
        }
    }

    /// An optional text parameter (blank counts as missing).
    pub fn opt_text(&self, name: &str) -> Option<String> {
        self.params
            .get(name)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }

    pub fn flag(&self, name: &str) -> bool {
        self.params.get(name).and_then(Value::as_bool).unwrap_or(false)
    }
}

pub fn read_request() -> Result<Request> {
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line).context("reading the request")?;
    serde_json::from_str(&line).context("parsing the request")
}

fn send(v: &Value) {
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{v}");
    let _ = out.flush();
}

/// Sends a host request (host.layers, host.notify, a command id...) and waits for the answer.
pub fn call(op: &str, params: Value) -> Result<Value> {
    send(&json!({ "call": { "op": op, "params": params } }));
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line).context("reading the host's answer")?;
    let reply: Value = serde_json::from_str(&line).context("parsing the host's answer")?;
    if let Some(e) = reply.get("error") {
        return Err(anyhow!(e.as_str().unwrap_or("host error").to_string()));
    }
    Ok(reply.get("ok").cloned().unwrap_or(Value::Null))
}

#[allow(dead_code)]
pub fn progress(text: &str) {
    send(&json!({ "progress": text }));
}

#[allow(dead_code)]
pub fn log(text: &str) {
    send(&json!({ "log": text }));
}

/// Writes the final result line.
pub fn finish(result: Result<Value>) {
    match result {
        Ok(v) => send(&json!({ "ok": v })),
        Err(e) => send(&json!({ "error": format!("{e:#}") })),
    }
}
__GEODB_EOF__
mkdir -p 'src'
cat > 'src/tools.rs' <<'__GEODB_EOF__'
//! Command and tool handlers. Tools get GeoJSON in and return layers + messages; they
//! make no host calls. Commands can call the host (host.layers, host.notify...).

use crate::backend::{self, validate_name, FieldType, WriteMode};
use crate::protocol::{self, Request};
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub fn dispatch(req: &Request) -> Result<Value> {
    match (req.kind.as_str(), req.id.as_str()) {
        ("command", "status") => status(),
        ("tool", "inspect") => inspect(req),
        ("tool", "load-layer") => load_layer(req),
        ("tool", "write-layer") => write_layer(req),
        ("tool", "add-field") => add_field(req),
        ("tool", "rename-field") => rename_field(req),
        ("tool", "drop-field") => drop_field(req),
        ("tool", "convert") => convert(req),
        (_, other) => bail!("unknown '{other}'"),
    }
}

fn output(layers: Vec<Value>, messages: Vec<String>) -> Value {
    json!({ "layers": layers, "messages": messages })
}

fn existing(req: &Request, name: &str) -> Result<PathBuf> {
    let p = PathBuf::from(req.text(name)?);
    if !p.exists() {
        bail!("'{}' does not exist", p.display());
    }
    Ok(p)
}

/// Copies a single-file database to `<file>.bak` before a destructive edit.
/// Folder databases (.gdb) are not copied: back those up yourself.
fn backup(path: &Path) -> Result<Option<PathBuf>> {
    if !path.is_file() {
        return Ok(None);
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".bak");
    let dest = path.with_file_name(name);
    std::fs::copy(path, &dest)?;
    Ok(Some(dest))
}

fn backup_note(b: Option<PathBuf>) -> Option<String> {
    Some(match b {
        Some(p) => format!("Backup written to {}", p.display()),
        None => "No backup made (folder database): back it up yourself first.".into(),
    })
}

fn feature_count(fc: &Value) -> usize {
    fc.get("features").and_then(Value::as_array).map_or(0, Vec::len)
}

fn status() -> Result<Value> {
    let layers = protocol::call("host.layers", json!({}))?;
    let n = layers.as_array().map_or(0, Vec::len);
    let gdal = backend::gdal_cli::available();
    let text = format!(
        "GeoPackage: native. GDAL formats: {}. The map has {n} layer(s).",
        gdal.as_deref().unwrap_or("NOT FOUND (install GDAL and put ogrinfo/ogr2ogr on PATH)")
    );
    protocol::call("host.notify", json!({ "text": text }))?;
    Ok(json!({ "layers": n, "gdal": gdal, "geopackage": "native" }))
}

fn inspect(req: &Request) -> Result<Value> {
    let path = existing(req, "path")?;
    let b = backend::open(&path);
    let layers = b.list_layers(&path)?;
    let mut msgs = vec![format!("{} - {} layer(s), via {}", path.display(), layers.len(), b.name())];
    for l in layers {
        msgs.push(format!(
            "{} [{}] {} features",
            l.name,
            l.geometry.as_deref().unwrap_or("table"),
            l.features.map_or("?".to_string(), |n| n.to_string())
        ));
        for f in &l.fields {
            msgs.push(format!("    {} : {}", f.name, f.ty));
        }
    }
    Ok(output(vec![], msgs))
}

fn load_layer(req: &Request) -> Result<Value> {
    let path = existing(req, "path")?;
    let layer = req.text("layer")?;
    validate_name("layer", &layer)?;
    let fc = backend::open(&path).load_geojson(&path, &layer)?;
    let n = feature_count(&fc);
    Ok(output(
        vec![json!({ "name": layer, "geojson": fc })],
        vec![format!("Loaded {n} feature(s) from {layer}")],
    ))
}

fn write_layer(req: &Request) -> Result<Value> {
    let input = req.text("input")?;
    let fc = req
        .layers
        .get(&input)
        .ok_or_else(|| anyhow::anyhow!("RustGIS did not send layer '{input}'"))?;
    let path = PathBuf::from(req.text("path")?);
    let table = req.text("table")?;
    validate_name("layer", &table)?;
    let mode = WriteMode::parse(&req.opt_text("mode").unwrap_or_else(|| "create".into()))?;

    let mut msgs = Vec::new();
    if mode == WriteMode::Replace {
        if !req.flag("confirm") {
            bail!("replace needs the 'Confirm replace' box ticked");
        }
        if path.exists() {
            msgs.extend(backup_note(backup(&path)?));
        }
    }
    let n = backend::open(&path).write_geojson(&path, &table, fc, mode)?;
    msgs.push(format!("Wrote {n} feature(s) to {table} in {}", path.display()));
    Ok(output(vec![], msgs))
}

fn add_field(req: &Request) -> Result<Value> {
    let path = existing(req, "path")?;
    let (table, field) = (req.text("table")?, req.text("field")?);
    validate_name("table", &table)?;
    validate_name("field", &field)?;
    let ty = FieldType::parse(&req.opt_text("type").unwrap_or_else(|| "text".into()))?;
    backend::open(&path).add_field(&path, &table, &field, ty)?;
    Ok(output(vec![], vec![format!("Added {field} to {table}")]))
}

fn rename_field(req: &Request) -> Result<Value> {
    let path = existing(req, "path")?;
    let (table, field, new) = (req.text("table")?, req.text("field")?, req.text("new_name")?);
    for (k, v) in [("table", &table), ("field", &field), ("field", &new)] {
        validate_name(k, v)?;
    }
    backend::open(&path).rename_field(&path, &table, &field, &new)?;
    Ok(output(vec![], vec![format!("Renamed {field} to {new} in {table}")]))
}

fn drop_field(req: &Request) -> Result<Value> {
    if !req.flag("confirm") {
        bail!("tick 'Confirm delete' to drop a field");
    }
    let path = existing(req, "path")?;
    let (table, field) = (req.text("table")?, req.text("field")?);
    validate_name("table", &table)?;
    validate_name("field", &field)?;
    let mut msgs: Vec<String> = backup_note(backup(&path)?).into_iter().collect();
    backend::open(&path).drop_field(&path, &table, &field)?;
    msgs.push(format!("Dropped {field} from {table}"));
    Ok(output(vec![], msgs))
}

/// Copies a layer between geodatabases/formats. Goes through GeoJSON, so it is meant
/// for small to medium layers and does not preserve exact field types (see README).
fn convert(req: &Request) -> Result<Value> {
    let src = existing(req, "path")?;
    let layer = req.text("layer")?;
    let dest = PathBuf::from(req.text("out_path")?);
    let table = req.opt_text("out_table").unwrap_or_else(|| layer.clone());
    validate_name("layer", &layer)?;
    validate_name("layer", &table)?;
    let mode = WriteMode::parse(&req.opt_text("mode").unwrap_or_else(|| "create".into()))?;

    let mut msgs = Vec::new();
    if mode == WriteMode::Replace {
        if !req.flag("confirm") {
            bail!("replace needs the 'Confirm replace' box ticked");
        }
        if dest.exists() {
            msgs.extend(backup_note(backup(&dest)?));
        }
    }
    let fc = backend::open(&src).load_geojson(&src, &layer)?;
    let n = backend::open(&dest).write_geojson(&dest, &table, &fc, mode)?;
    msgs.push(format!("Copied {n} feature(s) from {layer} to {table} in {}", dest.display()));
    Ok(output(vec![], msgs))
}
__GEODB_EOF__
echo "Project files created."
