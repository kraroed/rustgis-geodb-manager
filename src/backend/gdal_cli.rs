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
