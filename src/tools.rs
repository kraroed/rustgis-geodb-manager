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
    let gdal = backend::gdal_cli::probe();
    let text = match &gdal {
        Ok(v) => format!("GeoPackage: native. GDAL OK: {v}. The map has {n} layer(s)."),
        Err(e) => format!("GeoPackage: native. GDAL problem: {e}"),
    };
    protocol::call("host.notify", json!({ "text": text }))?;
    Ok(json!({
        "layers": n,
        "gdal": gdal.as_ref().ok(),
        "gdal_error": gdal.as_ref().err().map(|e| e.to_string()),
    }))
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
    let report = backend::open(&path).write_geojson(&path, &table, fc, mode)?;
    msgs.push(format!("Wrote {} feature(s) to {table} in {}", report.features, path.display()));
    msgs.extend(report.notes);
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
    let report = backend::open(&dest).write_geojson(&dest, &table, &fc, mode)?;
    msgs.push(format!(
        "Copied {} feature(s) from {layer} to {table} in {}",
        report.features,
        dest.display()
    ));
    msgs.extend(report.notes);
    Ok(output(vec![], msgs))
}
