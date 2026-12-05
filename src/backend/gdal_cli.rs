//! Generic backend: shells out to GDAL's `ogrinfo` and `ogr2ogr`, which gives access to
//! every format GDAL reads (File Geodatabase, Shapefile, GeoParquet, FlatGeobuf, DXF...).
//! Needs GDAL 3.7+ for `ogrinfo -json`, and 3.6+ to write File Geodatabase (OpenFileGDB).
//!
//! GDAL discovery, in order: the folder in the GEODB_GDAL_BIN environment variable, whatever
//! is on PATH, then well-known install folders (QGIS, OSGeo4W, Homebrew). A GDAL copy whose
//! PROJ database is broken (a known OSGeo4W problem) is skipped in favour of the next one.

use super::{quote_ident, Backend, FieldInfo, FieldType, LayerInfo, WriteMode, WriteReport};
use anyhow::{bail, Result};
use serde_json::Value;
use std::collections::BTreeSet;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

const ENV_BIN: &str = "GEODB_GDAL_BIN";
const PROJ_MISMATCH: &str = "DATABASE.LAYOUT.VERSION";

#[derive(Default, Clone, Copy)]
pub struct GdalCli;

fn exe_name(tool: &str) -> String {
    if cfg!(windows) {
        format!("{tool}.exe")
    } else {
        tool.to_string()
    }
}

/// Folders that may contain QGIS installs, e.g. "QGIS 3.44.12".
fn install_roots() -> Vec<PathBuf> {
    if cfg!(windows) {
        vec![PathBuf::from(
            std::env::var_os("ProgramFiles").unwrap_or_else(|| "C:\\Program Files".into()),
        )]
    } else if cfg!(target_os = "macos") {
        vec![PathBuf::from("/Applications")]
    } else {
        Vec::new()
    }
}

/// "QGIS 3.44.12" -> [3, 44, 12], so versions sort numerically (3.44 after 3.9).
fn version_key(p: &Path) -> Vec<u32> {
    p.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse().ok())
        .collect()
}

fn well_known_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for root in install_roots() {
        let Ok(rd) = std::fs::read_dir(&root) else { continue };
        let mut found: Vec<PathBuf> = rd
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("QGIS"))
            })
            .collect();
        found.sort_by_key(|p| version_key(p));
        found.reverse(); // newest first
        for p in found {
            dirs.push(if cfg!(target_os = "macos") { p.join("Contents/MacOS/bin") } else { p.join("bin") });
        }
    }
    if cfg!(windows) {
        dirs.push(PathBuf::from("C:\\OSGeo4W\\bin"));
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            dirs.push(PathBuf::from(local).join("Programs").join("OSGeo4W").join("bin"));
        }
    }
    if cfg!(target_os = "macos") {
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
    }
    dirs
}

fn candidates(tool: &str) -> Vec<PathBuf> {
    let exe = exe_name(tool);
    let mut out = Vec::new();
    if let Some(d) = std::env::var_os(ENV_BIN) {
        out.push(PathBuf::from(d).join(&exe));
    }
    out.push(PathBuf::from(&exe)); // resolved through PATH
    for d in well_known_dirs() {
        let p = d.join(&exe);
        if p.is_file() {
            out.push(p);
        }
    }
    out
}

struct Run {
    stdout: Vec<u8>,
    stderr: String,
    exe: PathBuf,
}

/// GDAL warnings from a run that still succeeded (type changes and the like), for the user.
fn warnings(stderr: &str) -> Vec<String> {
    stderr
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("Warning"))
        .map(|l| format!("GDAL: {l}"))
        .take(6)
        .collect()
}

/// Runs a GDAL tool, trying each candidate install in turn.
fn run_gdal_with(tool: &str, build: impl Fn(&mut Command)) -> Result<Run> {
    let mut proj_broken: Vec<PathBuf> = Vec::new();
    let mut other: Option<String> = None;

    for exe in candidates(tool) {
        let mut cmd = Command::new(&exe);
        build(&mut cmd);
        match cmd.output() {
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => other = Some(format!("{}: {e}", exe.display())),
            Ok(out) if out.status.success() => {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Ok(Run { stdout: out.stdout, stderr, exe });
            }
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                if stderr.contains(PROJ_MISMATCH) {
                    proj_broken.push(exe);
                } else {
                    bail!("{stderr}");
                }
            }
        }
    }

    if !proj_broken.is_empty() {
        let list: Vec<String> = proj_broken.iter().map(|p| p.display().to_string()).collect();
        bail!(
            "GDAL was found but its coordinate database (PROJ) is broken: {}. This is a known \
             problem with some OSGeo4W installs. Install QGIS (qgis.org) and this plugin will use \
             its GDAL, or set {ENV_BIN} to the bin folder of a GDAL that works.",
            list.join(", ")
        );
    }
    if let Some(e) = other {
        bail!("could not run GDAL: {e}");
    }
    bail!(
        "GDAL was not found. Install QGIS (qgis.org) or GDAL and put its bin folder on PATH, \
         or set {ENV_BIN} to the folder containing {}.",
        exe_name(tool)
    )
}

fn run_gdal(tool: &str, build: impl Fn(&mut Command)) -> Result<Vec<u8>> {
    run_gdal_with(tool, build).map(|r| r.stdout)
}

/// Checks that GDAL runs and can reproject (so PROJ is healthy). Returns a one-line
/// description such as "GDAL 3.10.1, released 2025/01/01 (C:\Program Files\QGIS 3.44.12\bin)".
pub fn probe() -> Result<String> {
    let mut tmp = tempfile::Builder::new().suffix(".geojson").tempfile()?;
    tmp.write_all(
        br#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[0,0]}}]}"#,
    )?;
    tmp.flush()?;
    let src = tmp.path().to_path_buf();
    let exe = run_gdal_with("ogr2ogr", |c| {
        c.args(["-f", "GeoJSON", "-t_srs", "EPSG:4326", "/vsistdout/"]).arg(&src);
    })?
    .exe;

    let dir = exe.parent().filter(|d| !d.as_os_str().is_empty());
    let sibling = match dir {
        Some(d) => d.join(exe_name("ogrinfo")),
        None => PathBuf::from(exe_name("ogrinfo")),
    };
    let version = Command::new(sibling)
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "GDAL (version unknown)".into());
    let place = dir.map(|d| d.display().to_string()).unwrap_or_else(|| "PATH".into());
    Ok(format!("{version} ({place})"))
}

/// File Geodatabases reserve the field name SHAPE (any case) for the geometry. A layer that
/// already has an attribute with that name (common in data that came from Esri tools) makes
/// ogr2ogr fail with "Field SHAPE already exists", so rename that attribute on the way in.
fn avoid_reserved_names(fc: &Value) -> (Value, Vec<String>) {
    let mut out = fc.clone();
    let mut notes = Vec::new();
    let Some(features) = out.get_mut("features").and_then(Value::as_array_mut) else {
        return (out, notes);
    };

    let mut keys: BTreeSet<String> = BTreeSet::new();
    for f in features.iter() {
        if let Some(p) = f.get("properties").and_then(Value::as_object) {
            keys.extend(p.keys().cloned());
        }
    }
    let mut renames: Vec<(String, String)> = Vec::new();
    for k in keys.iter().filter(|k| k.eq_ignore_ascii_case("shape")) {
        let mut new = format!("{k}_src");
        while keys.iter().any(|x| x.eq_ignore_ascii_case(&new)) {
            new.push('_');
        }
        renames.push((k.clone(), new));
    }
    if renames.is_empty() {
        return (out, notes);
    }
    for f in features.iter_mut() {
        if let Some(p) = f.get_mut("properties").and_then(Value::as_object_mut) {
            for (old, new) in &renames {
                if let Some(v) = p.remove(old) {
                    p.insert(new.clone(), v);
                }
            }
        }
    }
    for (old, new) in renames {
        notes.push(format!(
            "Renamed field {old} to {new}: File Geodatabases reserve SHAPE for the geometry."
        ));
    }
    (out, notes)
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

/// Names a File Geodatabase reserves: the geometry column and the row id column.
const GDB_RESERVED: [&str; 2] = ["SHAPE", "OBJECTID"];

/// Copies one layer between datasets with a single ogr2ogr call, so field types and the
/// source coordinate system are kept (unlike the GeoJSON route) and nothing is held in memory.
pub fn copy_layer(
    src: &Path,
    layer: &str,
    dest: &Path,
    table: &str,
    mode: WriteMode,
    keep_int64: bool,
) -> Result<WriteReport> {
    let driver = driver_for(dest)?;
    let info = GdalCli.list_layers(src)?.into_iter().find(|l| l.name == layer);
    let mut notes = Vec::new();
    let mut select: Option<String> = None;

    // A File Geodatabase reserves SHAPE and OBJECTID. Data that came from Esri tools often has
    // attributes with those names (OBJECTID usually differs from the source row id), which makes
    // GDAL fail. Keep the data, rename the attribute.
    if driver == "OpenFileGDB" {
        if let Some(info) = &info {
            let mut renamed: Vec<(String, String)> = Vec::new();
            for f in &info.fields {
                if GDB_RESERVED.iter().any(|r| f.name.eq_ignore_ascii_case(r)) {
                    let mut new = format!("{}_src", f.name);
                    while info.fields.iter().any(|x| x.name.eq_ignore_ascii_case(&new))
                        || renamed.iter().any(|(_, n)| n.eq_ignore_ascii_case(&new))
                    {
                        new.push('_');
                    }
                    renamed.push((f.name.clone(), new));
                }
            }
            if !renamed.is_empty() {
                let cols: Vec<String> = info
                    .fields
                    .iter()
                    .map(|f| match renamed.iter().find(|(old, _)| *old == f.name) {
                        Some((old, new)) => format!("{} AS {}", quote_ident(old), quote_ident(new)),
                        None => quote_ident(&f.name),
                    })
                    .collect();
                select = Some(format!("SELECT {} FROM {}", cols.join(", "), quote_ident(layer)));
                for (old, new) in &renamed {
                    notes.push(format!(
                        "Renamed field {old} to {new}: File Geodatabases reserve SHAPE (geometry) and OBJECTID (row id)."
                    ));
                }
            }
        }
    }

    let attempt = |no_arrow: bool| {
        // After a failed first try the target layer may exist half-written; a retry in
        // "create" mode may therefore overwrite it (it did not exist before, or try 1 would
        // have refused with "already exists").
        let effective = if no_arrow && mode == WriteMode::Create { WriteMode::Replace } else { mode };
        let exists = dest.exists();
        run_gdal_with("ogr2ogr", |c| {
            if no_arrow {
                c.args(["--config", "OGR2OGR_USE_ARROW_API", "NO"]);
            }
            c.args(["-f", driver]);
            if exists {
                c.arg("-update");
            }
            match effective {
                WriteMode::Append => {
                    c.arg("-append");
                }
                WriteMode::Replace => {
                    c.arg("-overwrite");
                }
                WriteMode::Create => {}
            }
            if keep_int64 && driver == "OpenFileGDB" {
                c.args(["-lco", "TARGET_ARCGIS_VERSION=ARCGIS_PRO_3_2_OR_LATER"]);
            }
            c.arg("-nln").arg(table).arg(dest).arg(src);
            match &select {
                Some(sql) => {
                    c.arg("-sql").arg(sql);
                }
                None => {
                    c.arg(layer);
                }
            }
        })
    };

    let run = match attempt(false) {
        // Fallback for row-id/field clashes this plugin does not know about: GDAL's older,
        // slower row-by-row path is more forgiving. Not retried when appending, because a
        // half-finished first try could leave partial rows behind.
        Err(e) if mode != WriteMode::Append && format!("{e:#}").contains("WriteArrowBatch") => {
            notes.push("GDAL's fast copy path failed, so the layer was copied row by row.".into());
            attempt(true)?
        }
        other => other?,
    };
    notes.extend(warnings(&run.stderr));
    let features = info.and_then(|i| i.features).unwrap_or(0) as usize;
    Ok(WriteReport { features, notes })
}

impl GdalCli {
    fn sql(&self, path: &Path, statement: &str) -> Result<()> {
        run_gdal("ogrinfo", |c| {
            c.arg("-update").arg(path).arg("-sql").arg(statement);
        })?;
        Ok(())
    }
}

impl Backend for GdalCli {
    fn name(&self) -> &'static str {
        "GDAL"
    }

    fn list_layers(&self, path: &Path) -> Result<Vec<LayerInfo>> {
        let out = run_gdal("ogrinfo", |c| {
            c.args(["-json", "-so", "-al"]).arg(path);
        })?;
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
        let out = run_gdal("ogr2ogr", |c| {
            c.args(["-f", "GeoJSON", "-t_srs", "EPSG:4326", "/vsistdout/"]).arg(path).arg(layer);
        })?;
        Ok(serde_json::from_slice(&out)?)
    }

    fn write_geojson(&self, path: &Path, table: &str, fc: &Value, mode: WriteMode) -> Result<WriteReport> {
        let driver = driver_for(path)?;
        let mut notes = Vec::new();
        let fixed;
        let fc: &Value = if driver == "OpenFileGDB" {
            let (v, n) = avoid_reserved_names(fc);
            notes = n;
            fixed = v;
            &fixed
        } else {
            fc
        };
        let tmp = tempfile::Builder::new().suffix(".geojson").tempfile()?;
        serde_json::to_writer(tmp.as_file(), fc)?;
        let src = tmp.path().to_path_buf();
        let exists = path.exists();

        let run = run_gdal_with("ogr2ogr", |c| {
            c.args(["-f", driver]);
            if exists {
                c.arg("-update");
            }
            match mode {
                WriteMode::Append => {
                    c.arg("-append");
                }
                WriteMode::Replace => {
                    c.arg("-overwrite");
                }
                WriteMode::Create => {} // ogr2ogr refuses if the layer already exists
            }
            c.arg("-nln").arg(table).arg(path).arg(&src);
        })?;
        notes.extend(warnings(&run.stderr));
        let features = fc.get("features").and_then(Value::as_array).map_or(0, Vec::len);
        Ok(WriteReport { features, notes })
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn collection(props: Value) -> Value {
        json!({ "type": "FeatureCollection", "features": [
            { "type": "Feature", "properties": props, "geometry": null } ] })
    }

    #[test]
    fn shape_attribute_is_renamed_in_any_case() {
        let (out, notes) = avoid_reserved_names(&collection(json!({ "Shape": 1, "name": "a" })));
        let props = &out["features"][0]["properties"];
        assert!(props.get("Shape").is_none());
        assert_eq!(props["Shape_src"], 1);
        assert_eq!(props["name"], "a");
        assert_eq!(notes.len(), 1);
    }

    #[test]
    fn replacement_name_avoids_existing_fields() {
        let (out, _) = avoid_reserved_names(&collection(json!({ "SHAPE": 1, "SHAPE_src": 2 })));
        let props = &out["features"][0]["properties"];
        assert_eq!(props["SHAPE_src"], 2, "must not overwrite an existing field");
        assert_eq!(props["SHAPE_src_"], 1);
    }

    #[test]
    fn clean_data_is_left_alone() {
        let input = collection(json!({ "name": "a", "height": 2 }));
        let (out, notes) = avoid_reserved_names(&input);
        assert_eq!(out, input);
        assert!(notes.is_empty());
    }

    #[test]
    fn qgis_folders_sort_by_version_number() {
        let nine = version_key(Path::new("QGIS 3.9"));
        let forty_four = version_key(Path::new("QGIS 3.44.12"));
        assert_eq!(forty_four, vec![3, 44, 12]);
        assert!(nine < forty_four);
    }

    #[test]
    fn only_warning_lines_are_reported() {
        let stderr = "Warning 1: Field A of type Integer64 will be written as a Float64.\n\
                      ERROR 1: something else\n  Warning 6: Normalized field name\n";
        let w = warnings(stderr);
        assert_eq!(w.len(), 2);
        assert!(w[0].starts_with("GDAL: Warning 1"));
    }
}
