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
        ("command", "browser-state") => browser_state(),
        ("command", "browser-map-layer") => browser_map_layer(req),
        ("command", "browser-select") => browser_select(req),
        ("command", "browser-catalog") => browser_catalog(req),
        ("command", "browser-convert") => browser_convert(req),
        ("command", "browser-load") => browser_load(req),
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

/// Resolves a source dataset selected with RustGIS's native file picker, or a
/// manually entered File Geodatabase folder path. Exactly one must be supplied.
fn source_path(req: &Request) -> Result<PathBuf> {
    let file = req.opt_text("path");
    let folder = req.opt_text("folder_path");
    let path = match (file, folder) {
        (Some(_), Some(_)) => bail!("choose either a source file or a File Geodatabase folder, not both"),
        (Some(path), None) => PathBuf::from(path),
        (None, Some(path)) => PathBuf::from(path),
        (None, None) => bail!("select a source file or enter a File Geodatabase folder path"),
    };
    if !path.exists() {
        bail!("'{}' does not exist", path.display());
    }
    Ok(path)
}

/// Creates a non-overwriting recovery copy before an operation that can replace or
/// remove existing data. GeoPackages use SQLite's online snapshot mechanism so committed
/// WAL content is included; folder databases and Shapefiles are copied as complete datasets.
fn backup(path: &Path) -> Result<PathBuf> {
    use std::ffi::OsString;
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::time::Duration;

    fn candidate(path: &Path, index: usize) -> Result<PathBuf> {
        let mut name: OsString = path.file_name()
            .ok_or_else(|| anyhow::anyhow!("cannot make a backup of '{}'", path.display()))?
            .to_os_string();
        name.push(if index == 0 { ".bak".to_string() } else { format!(".bak.{index}") });
        Ok(path.with_file_name(name))
    }

    fn copy_directory_contents(source: &Path, destination: &Path) -> Result<()> {
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let target = destination.join(entry.file_name());
            if kind.is_dir() {
                fs::create_dir(&target)?;
                copy_directory_contents(&entry.path(), &target)?;
            } else if kind.is_file() {
                fs::copy(entry.path(), target)?;
            } else {
                bail!("cannot safely back up special file '{}'", entry.path().display());
            }
        }
        Ok(())
    }

    let source_type = fs::symlink_metadata(path)?.file_type();
    if source_type.is_symlink() || (!source_type.is_file() && !source_type.is_dir()) {
        bail!("cannot safely back up special file or symlink '{}'", path.display());
    }

    if source_type.is_dir() {
        for index in 0..10_000 {
            let dest = candidate(path, index)?;
            if dest.exists() { continue; }
            match fs::create_dir(&dest) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            }
            match copy_directory_contents(path, &dest) {
                Ok(()) => return Ok(dest),
                Err(error) => {
                    let _ = fs::remove_dir_all(&dest);
                    return Err(error.into());
                }
            }
        }
        bail!("could not find an unused backup name for '{}'", path.display());
    }

    let extension = path.extension().and_then(|v| v.to_str()).unwrap_or("");
    if extension.eq_ignore_ascii_case("gpkg") {
        let source = rusqlite::Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        source.busy_timeout(Duration::from_secs(10))?;
        for index in 0..10_000 {
            let dest = candidate(path, index)?;
            if dest.exists() { continue; }
            // VACUUM INTO takes a consistent SQLite snapshot, including committed WAL data.
            // It refuses to overwrite an existing destination.
            let dest_sql = dest.to_str()
                .ok_or_else(|| anyhow::anyhow!("GeoPackage backup path is not valid UTF-8: '{}'", dest.display()))?;
            match source.execute("VACUUM INTO ?1", [dest_sql]) {
                Ok(_) => return Ok(dest),
                Err(error) if error.to_string().to_ascii_lowercase().contains("already exists") => {
                    // Another process may have claimed this name after the existence check.
                    // Never remove a path we did not create; try the next recovery-point name.
                    continue;
                }
                Err(error) => return Err(error.into()),
            }
        }
        bail!("could not find an unused backup name for '{}'", path.display());
    }

    if extension.eq_ignore_ascii_case("shp") {
        let stem = path.file_stem().and_then(|v| v.to_str()).unwrap_or("");
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        for index in 0..10_000 {
            let dest = candidate(path, index)?;
            if dest.exists() { continue; }
            match fs::create_dir(&dest) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            }
            let result = (|| -> Result<()> {
                let mut copied = false;
                let prefix = format!("{stem}.");
                for entry in fs::read_dir(parent)? {
                    let entry = entry?;
                    let file_name = entry.file_name();
                    if entry.file_type()?.is_file()
                        && file_name.to_string_lossy().to_ascii_lowercase()
                            .starts_with(&prefix.to_ascii_lowercase())
                    {
                        fs::copy(entry.path(), dest.join(&file_name))?;
                        copied |= path.file_name().is_some_and(|expected| file_name.to_string_lossy().eq_ignore_ascii_case(&expected.to_string_lossy()));
                    }
                }
                if !copied { bail!("Shapefile '{}' was not included in its backup", path.display()); }
                Ok(())
            })();
            match result {
                Ok(()) => return Ok(dest),
                Err(error) => { let _ = fs::remove_dir_all(&dest); return Err(error); }
            }
        }
        bail!("could not find an unused backup name for '{}'", path.display());
    }

    for index in 0..10_000 {
        let dest = candidate(path, index)?;
        let mut output = match OpenOptions::new().write(true).create_new(true).open(&dest) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        };
        let result = (|| -> Result<()> {
            let mut input = fs::File::open(path)?;
            std::io::copy(&mut input, &mut output)?;
            output.flush()?;
            output.sync_all()?;
            Ok(())
        })();
        match result {
            Ok(()) => return Ok(dest),
            Err(error) => { let _ = fs::remove_file(&dest); return Err(error); }
        }
    }
    bail!("could not find an unused backup name for '{}'", path.display())
}

fn backup_note(path: PathBuf) -> String {
    format!("Backup written to {}", path.display())
}

fn feature_count(fc: &Value) -> usize {
    fc.get("features").and_then(Value::as_array).map_or(0, Vec::len)
}


/// Reads panel values from the ABI envelope or the parameter form used by
/// command invocations. RustGIS panel forms are nested under their widget id
/// (here "source"), while some callers flatten the form fields.
fn panel_values(req: &Request) -> &Value {
    req.panel.get("values")
        .or_else(|| req.params.get("panel").and_then(|p| p.get("values")))
        .or_else(|| req.params.get("panel"))
        .unwrap_or(&req.panel)
}

fn panel_form_text(req: &Request, form: &str, field: &str) -> Option<String> {
    let values = panel_values(req);
    nonempty_text(values.get(form).and_then(|v| v.get(field)))
        .or_else(|| nonempty_text(req.params.get(form).and_then(|v| v.get(field))))
        .or_else(|| nonempty_text(values.get(field)))
        .or_else(|| nonempty_text(req.params.get(field)))
        // Be tolerant of host adapters that wrap form values differently.
        // Field ids are unique within this panel, so a recursive fallback is unambiguous.
        .or_else(|| find_text_field(values, field))
        .or_else(|| find_text_field(&req.params, field))
}

fn find_text_field(value: &Value, field: &str) -> Option<String> {
    match value {
        Value::Object(object) => {
            nonempty_text(object.get(field))
                .or_else(|| object.values().find_map(|child| find_text_field(child, field)))
        }
        Value::Array(items) => items.iter().find_map(|child| find_text_field(child, field)),
        _ => None,
    }
}

/// Reports only structural field names when the Browser form value is missing.
/// Never includes entered paths or any other user-supplied field contents.
fn conversion_path_diagnostic(req: &Request) -> String {
    fn keys(value: Option<&Value>) -> String {
        value.and_then(Value::as_object)
            .map(|object| {
                let mut names: Vec<_> = object.keys().cloned().collect();
                names.sort();
                if names.is_empty() { "(none)".to_string() } else { names.join(", ") }
            })
            .unwrap_or_else(|| "(not an object)".to_string())
    }

    fn form_fields(value: Option<&Value>) -> String {
        let form = value.and_then(Value::as_object)
            .and_then(|values| values.get("convert-options"))
            .and_then(Value::as_object);
        form.map(|fields| {
            let mut names: Vec<_> = fields.keys().cloned().collect();
            names.sort();
            if names.is_empty() { "(none)".to_string() } else { names.join(", ") }
        }).unwrap_or_else(|| "(convert-options form not present)".to_string())
    }

    let values = req.panel.get("values");
    let params_panel = req.params.get("panel");
    format!(
        "Enter an output dataset path first. Diagnostic (field names only): panel keys [{}]; panel.values keys [{}]; convert-options fields [{}]; params keys [{}]; params.panel keys [{}].",
        keys(Some(&req.panel)),
        keys(values),
        form_fields(values),
        keys(Some(&req.params)),
        keys(params_panel)
    )
}

fn nonempty_text(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn browser_path(req: &Request) -> Option<String> {
    let values = panel_values(req);

    // Canonical panel ABI: panel.values.source.path (form widget "source",
    // field "path"). Also accept direct panel.values.path for older callers.
    nonempty_text(values.get("source").and_then(|v| v.get("path")))
        .or_else(|| nonempty_text(values.get("path")))
        // Some host command adapters expose the form object directly.
        .or_else(|| nonempty_text(values.get("source")))
        // Compatibility with command adapters that put widget values in params.
        .or_else(|| nonempty_text(req.params.get("source").and_then(|v| v.get("path"))))
        .or_else(|| nonempty_text(req.params.get("path")))
}

fn saved_browser_path() -> Result<Option<String>> {
    let settings = protocol::call("host.settings", json!({}))?;
    Ok(settings.get("geodb_browser_path").and_then(Value::as_str).map(str::to_string))
}

fn catalog_nodes(path: &Path) -> Result<(Vec<Value>, usize, usize)> {
    let layers = backend::open(path).list_layers(path)?;
    let mut feature_nodes = Vec::new();
    let mut table_nodes = Vec::new();
    for layer in layers {
        let is_feature = layer.geometry.as_ref().is_some_and(|g| !g.trim().is_empty());
        let label = if is_feature {
            format!("{} — {}", layer.name, layer.geometry.as_deref().unwrap_or("Feature"))
        } else {
            format!("{} — Attribute table", layer.name)
        };
        let mut node = json!({
            "id": format!("{}:{}", if is_feature { "layer" } else { "table" }, layer.name),
            "label": label
        });
        if let Some(count) = layer.features {
            node["count"] = json!(count);
        }
        if is_feature { feature_nodes.push(node); } else { table_nodes.push(node); }
    }
    let feature_count = feature_nodes.len();
    let table_count = table_nodes.len();
    let mut roots = Vec::new();
    if !feature_nodes.is_empty() {
        roots.push(json!({"id":"__feature_layers","label":"Feature Layers","count":feature_count,"children":feature_nodes}));
    }
    if !table_nodes.is_empty() {
        roots.push(json!({"id":"__attribute_tables","label":"Attribute Tables","count":table_count,"children":table_nodes}));
    }
    Ok((roots, feature_count, table_count))
}

/// Converts RustGIS's current project layer list into searchable panel tree nodes.
fn map_layer_nodes(layers: &Value) -> (Vec<Value>, String) {
    let Some(items) = layers.as_array() else {
        return (Vec::new(), "RustGIS did not return a map layer list.".to_string());
    };
    let mut nodes = Vec::new();
    for layer in items {
        let id = layer.get("id").and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| layer.get("id").and_then(Value::as_i64).map(|v| v.to_string()));
        let Some(id) = id else { continue };
        let name = layer.get("name").and_then(Value::as_str).unwrap_or("Unnamed layer");
        let kind = if layer.get("raster").and_then(Value::as_bool) == Some(true) {
            "Raster"
        } else {
            layer.get("geometry").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("Vector/table")
        };
        let mut label = format!("{name} — {kind}");
        if layer.get("visible").and_then(Value::as_bool) == Some(false) {
            label.push_str(" (hidden)");
        }
        let mut node = json!({"id": format!("layer:{id}"), "label": label});
        if let Some(count) = layer.get("features").and_then(Value::as_u64) {
            node["count"] = json!(count);
        }
        nodes.push(node);
    }
    let count = nodes.len();
    (nodes, format!("{count} map layer(s) currently loaded. Select a layer to view its details."))
}

fn browser_map_layer(req: &Request) -> Result<Value> {
    let selected = panel_values(req).get("map-layers").and_then(Value::as_str)
        .or_else(|| req.params.get("map-layers").and_then(Value::as_str))
        .ok_or_else(|| anyhow::anyhow!("Select a map layer to view its details."))?;
    let id = selected.strip_prefix("layer:")
        .ok_or_else(|| anyhow::anyhow!("The selected map layer is invalid. Refresh the list."))?;
    let layers = protocol::call("host.layers", json!({}))?;
    let layer = layers.as_array().and_then(|items| items.iter().find(|item| {
        item.get("id").and_then(Value::as_str) == Some(id)
            || item.get("id").and_then(Value::as_i64).is_some_and(|v| v.to_string() == id)
    })).ok_or_else(|| anyhow::anyhow!("That layer is no longer in the map. Refresh the list."))?;
    let name = layer.get("name").and_then(Value::as_str).unwrap_or("Unnamed layer");
    let kind = if layer.get("raster").and_then(Value::as_bool) == Some(true) {
        "Raster"
    } else {
        layer.get("geometry").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("Vector/table")
    };
    let count = layer.get("features").and_then(Value::as_u64).map(|n| n.to_string()).unwrap_or_else(|| "not reported".to_string());
    let loaded = layer.get("loaded").and_then(Value::as_u64).map(|n| n.to_string()).unwrap_or_else(|| "not reported".to_string());
    let crs = layer.get("crs").and_then(Value::as_str).unwrap_or("not reported");
    let visibility = if layer.get("visible").and_then(Value::as_bool) == Some(false) { "Hidden" } else { "Visible" };
    let group = layer.get("group").and_then(Value::as_str).unwrap_or("Ungrouped");
    let fields = layer.get("fields").and_then(Value::as_array).map(|items| {
        items.iter().map(|field| {
            let name = field.get("name").and_then(Value::as_str).unwrap_or("?");
            let ty = field.get("type").and_then(Value::as_str).unwrap_or("unknown type");
            format!("{name} ({ty})")
        }).collect::<Vec<_>>().join(", ")
    }).filter(|s| !s.is_empty()).unwrap_or_else(|| "None reported".to_string());
    let details = format!("{name}\nType: {kind}\nFeatures: {count}\nLoaded in memory: {loaded}\nCRS: {crs}\nVisibility: {visibility}\nGroup: {group}\nFields: {fields}");
    Ok(json!({"panel":{"items":{"map-layer-details":{"text":details}}}}))
}

/// Form fields are dynamic panel state in RustGIS ABI 1; they are not declared
/// in the panel manifest. Return them whenever the Browser state is refreshed.
fn browser_convert_fields() -> Vec<Value> {
    vec![
        json!({
            "id":"out_path","kind":"text","label":"Output dataset path",
            "help":"Enter a destination such as C:\\data\\export.gpkg.","required":true
        }),
        json!({
            "id":"out_table","kind":"text","label":"Output layer name",
            "help":"Leave blank to keep the source name."
        }),
        json!({
            "id":"mode","kind":"select","label":"If output exists",
            "choices":["create","append","replace"],"default":"create"
        }),
        json!({
            "id":"keep_int64","kind":"checkbox","label":"Keep 64-bit integers (File Geodatabase only)",
            "default":false
        }),
        json!({
            "id":"confirm","kind":"checkbox","label":"Confirm replace (a .bak copy is made first)",
            "default":false
        })
    ]
}

fn browser_state() -> Result<Value> {
    let path = saved_browser_path()?;
    let map_layers = protocol::call("host.layers", json!({}))?;
    let (map_nodes, map_message) = map_layer_nodes(&map_layers);
    let (nodes, message) = match path.as_deref() {
        Some(p) if Path::new(p).exists() => {
            let (nodes, features, tables) = catalog_nodes(Path::new(p))?;
            (nodes, format!("{} feature layer(s), {} attribute table(s) — {}", features, tables, p))
        }
        Some(p) => (Vec::new(), format!("Previous dataset not found: {p}. Enter a new path.")),
        None => (Vec::new(), "Enter a dataset path and click Load Catalog.".to_string())
    };
    Ok(json!({"panel":{
        "values":{"source":{"path":path},"catalog":null},
        "items":{
            "catalog":{"nodes":nodes},
            "catalog-status":{"text":message},
            "map-layers":{"nodes":map_nodes},
            "map-layers-status":{"text":map_message},
            "map-layer-details":{"text":"Select a map layer above to inspect its properties."},
            "convert-options":{"fields":browser_convert_fields()}
        }
    }}))
}

fn browser_catalog(req: &Request) -> Result<Value> {
    let path = browser_path(req)
        .or(saved_browser_path()?)
        .ok_or_else(|| anyhow::anyhow!("Enter a dataset file path or a .gdb folder path first."))?;
    let source = PathBuf::from(&path);
    if !source.exists() {
        bail!("'{}' does not exist", source.display());
    }
    protocol::call("host.setSettings", json!({"values":{"geodb_browser_path":path}}))?;
    let (nodes, features, tables) = catalog_nodes(&source)?;
    Ok(json!({"panel":{
        "values":{"catalog":null},
        "items":{
            "catalog":{"nodes":nodes},
            "catalog-status":{"text":format!("Found {features} feature layer(s) and {tables} attribute table(s) in {}.", source.display())}
        }
    }}))
}

/// Keeps selection and actions tied to the one Browser catalog tree.
fn browser_select(req: &Request) -> Result<Value> {
    let selected = panel_values(req).get("catalog").and_then(Value::as_str)
        .or_else(|| req.params.get("catalog").and_then(Value::as_str));
    let details = match selected {
        Some(value) => match value.split_once(':') {
            Some(("layer", name)) => format!("Feature layer: {}\nReady to load or convert.", name),
            Some(("table", name)) => format!("Attribute table: {}\nReady to load or convert.", name),
            _ => "Select a feature layer or attribute table, not a catalog heading.".to_string(),
        },
        None => "Select a feature layer or attribute table.".to_string(),
    };
    Ok(json!({"panel":{"items":{"catalog-selection":{"text":details}}}}))
}

/// Converts the item selected from the Browser catalog without requiring its name to be typed.
/// The source dataset is the same saved catalog source; output options remain explicit.
fn browser_convert(req: &Request) -> Result<Value> {
    let values = panel_values(req);
    let selected = values.get("catalog").and_then(Value::as_str)
        .or_else(|| req.params.get("catalog").and_then(Value::as_str))
        .ok_or_else(|| anyhow::anyhow!("Select a feature layer or attribute table in the catalog first."))?;
    let (kind, layer) = selected.split_once(':')
        .ok_or_else(|| anyhow::anyhow!("The selected catalog item is invalid. Reload the catalog."))?;
    if kind != "layer" && kind != "table" {
        bail!("Select a catalog item, not a heading.");
    }
    validate_name("layer", layer)?;
    let source = PathBuf::from(saved_browser_path()?
        .ok_or_else(|| anyhow::anyhow!("Load a dataset catalog first."))?);
    if !source.exists() {
        bail!("The catalog source no longer exists. Load the catalog again.");
    }
    let out_path_text = panel_form_text(req, "convert-options", "out_path")
        .ok_or_else(|| anyhow::anyhow!("{}", conversion_path_diagnostic(req)))?;
    let out_path = PathBuf::from(out_path_text);
    let out_table = panel_form_text(req, "convert-options", "out_table").unwrap_or_else(|| layer.to_string());
    validate_name("layer", &out_table)?;
    let mode = WriteMode::parse(&panel_form_text(req, "convert-options", "mode").unwrap_or_else(|| "create".into()))?;
    let keep_int64 = values.get("convert-options").and_then(|v| v.get("keep_int64")).and_then(Value::as_bool)
        .or_else(|| req.params.get("convert-options").and_then(|v| v.get("keep_int64")).and_then(Value::as_bool))
        .or_else(|| req.params.get("keep_int64").and_then(Value::as_bool)).unwrap_or(false);
    let confirm = values.get("convert-options").and_then(|v| v.get("confirm")).and_then(Value::as_bool)
        .or_else(|| req.params.get("convert-options").and_then(|v| v.get("confirm")).and_then(Value::as_bool))
        .or_else(|| req.params.get("confirm").and_then(Value::as_bool)).unwrap_or(false);
    let mut messages = Vec::new();
    if mode == WriteMode::Replace {
        if !confirm {
            bail!("replace needs the 'Confirm replace' box ticked");
        }
        if out_path.exists() {
            messages.push(backup_note(backup(&out_path)?));
        }
    }
    let report = backend::gdal_cli::copy_layer(&source, layer, &out_path, &out_table, mode, keep_int64)?;
    messages.push(format!("Copied {} feature(s) from {layer} to {out_table} in {}", report.features, out_path.display()));
    messages.extend(report.notes);
    Ok(json!({"panel":{"items":{"convert-status":{"text":messages.join("\n")}}}}))
}

fn browser_load(req: &Request) -> Result<Value> {
    let values = panel_values(req);
    let selected = values.get("catalog").and_then(Value::as_str)
        .or_else(|| req.params.get("catalog").and_then(Value::as_str))
        .ok_or_else(|| anyhow::anyhow!("Select a feature layer or attribute table in the catalog first."))?;
    let (kind, name) = selected.split_once(':')
        .ok_or_else(|| anyhow::anyhow!("The selected catalog item is invalid. Reload the catalog."))?;
    if kind != "layer" && kind != "table" {
        bail!("Select an item, not a catalog heading.");
    }
    validate_name("layer", name)?;
    let path = saved_browser_path()?
        .ok_or_else(|| anyhow::anyhow!("Load a dataset catalog first."))?;
    let source = PathBuf::from(path);
    if !source.exists() {
        bail!("The catalog source no longer exists. Load the catalog again.");
    }
    let geojson = backend::open(&source).load_geojson(&source, name)?;
    protocol::call("host.addLayer", json!({"name":name,"geojson":geojson}))?;
    let kind_label = if kind == "layer" { "feature layer" } else { "attribute table" };
    let message = format!("Loaded {kind_label} '{name}' into the map.");
    protocol::call("host.notify", json!({"text":message}))?;
    Ok(json!({"panel":{"items":{"catalog-status":{"text":message}}}}))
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
    let path = source_path(req)?;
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
    let path = source_path(req)?;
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
            msgs.push(backup_note(backup(&path)?));
        }
    }
    let report = backend::open(&path).write_geojson(&path, &table, fc, mode)?;
    msgs.push(format!("Wrote {} feature(s) to {table} in {}", report.features, path.display()));
    msgs.extend(report.notes);
    Ok(output(vec![], msgs))
}

fn add_field(req: &Request) -> Result<Value> {
    let path = source_path(req)?;
    let (table, field) = (req.text("table")?, req.text("field")?);
    validate_name("table", &table)?;
    validate_name("field", &field)?;
    let ty = FieldType::parse(&req.opt_text("type").unwrap_or_else(|| "text".into()))?;
    backend::open(&path).add_field(&path, &table, &field, ty)?;
    Ok(output(vec![], vec![format!("Added {field} to {table}")]))
}

fn rename_field(req: &Request) -> Result<Value> {
    let path = source_path(req)?;
    let (table, field, new) = (req.text("table")?, req.text("field")?, req.text("new_name")?);
    for (k, v) in [("table", &table), ("field", &field), ("field", &new)] {
        validate_name(k, v)?;
    }
    let backup = backup(&path)?;
    backend::open(&path).rename_field(&path, &table, &field, &new)?;
    Ok(output(vec![], vec![backup_note(backup), format!("Renamed {field} to {new} in {table}")]))
}

fn drop_field(req: &Request) -> Result<Value> {
    if !req.flag("confirm") {
        bail!("tick 'Confirm delete' to drop a field");
    }
    let path = source_path(req)?;
    let (table, field) = (req.text("table")?, req.text("field")?);
    validate_name("table", &table)?;
    validate_name("field", &field)?;
    let mut msgs: Vec<String> = vec![backup_note(backup(&path)?)];
    backend::open(&path).drop_field(&path, &table, &field)?;
    msgs.push(format!("Dropped {field} from {table}"));
    Ok(output(vec![], msgs))
}

/// Copies a layer between geodatabases/formats with one ogr2ogr call, which keeps field
/// types and the source coordinate system.
fn convert(req: &Request) -> Result<Value> {
    let src = source_path(req)?;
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
            msgs.push(backup_note(backup(&dest)?));
        }
    }
    let report = backend::gdal_cli::copy_layer(&src, &layer, &dest, &table, mode, req.flag("keep_int64"))?;
    msgs.push(format!(
        "Copied {} feature(s) from {layer} to {table} in {}",
        report.features,
        dest.display()
    ));
    msgs.extend(report.notes);
    Ok(output(vec![], msgs))
}

#[cfg(test)]
mod backup_tests {
    use super::backup;
    use std::fs;

    fn request_with_params(params: serde_json::Value) -> crate::protocol::Request {
        crate::protocol::Request {
            abi: 1,
            kind: "tool".into(),
            id: "inspect".into(),
            params,
            layers: std::collections::HashMap::new(),
            lang: "en".into(),
            panel: serde_json::Value::Null,
        }
    }

    #[test]
    fn source_path_accepts_selected_file_path() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("roads.gpkg");
        fs::write(&source, b"dataset").unwrap();
        let req = request_with_params(serde_json::json!({"path": source.to_string_lossy()}));
        assert_eq!(super::source_path(&req).unwrap(), source);
    }

    #[test]
    fn source_path_accepts_file_geodatabase_folder_path() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("sample.gdb");
        fs::create_dir(&source).unwrap();
        let req = request_with_params(serde_json::json!({"folder_path": source.to_string_lossy()}));
        assert_eq!(super::source_path(&req).unwrap(), source);
    }

    #[test]
    fn source_path_rejects_missing_or_ambiguous_inputs() {
        let missing = request_with_params(serde_json::json!({}));
        assert!(super::source_path(&missing).is_err());
        let both = request_with_params(serde_json::json!({"path": "data.gpkg", "folder_path": "data.gdb"}));
        assert!(super::source_path(&both).is_err());
    }

    #[test]
    fn folder_geodatabase_backup_is_recursive() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("sample.gdb");
        fs::create_dir_all(source.join("nested")).unwrap();
        fs::write(source.join("a00000001.gdbtable"), b"table").unwrap();
        fs::write(source.join("nested").join("metadata"), b"metadata").unwrap();

        let destination = backup(&source).unwrap();
        assert_eq!(destination, temp.path().join("sample.gdb.bak"));
        assert_eq!(fs::read(destination.join("a00000001.gdbtable")).unwrap(), b"table".to_vec());
        assert_eq!(fs::read(destination.join("nested").join("metadata")).unwrap(), b"metadata".to_vec());
    }

    #[test]
    fn shapefile_backup_includes_same_stem_sidecars() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("roads.shp");
        for name in ["roads.shp", "roads.dbf", "roads.shx", "roads.prj", "roads.shp.xml", "other.dbf"] {
            fs::write(temp.path().join(name), name.as_bytes()).unwrap();
        }

        let destination = backup(&source).unwrap();
        for name in ["roads.shp", "roads.dbf", "roads.shx", "roads.prj", "roads.shp.xml"] {
            assert!(destination.join(name).is_file(), "missing {name}");
        }
        assert!(!destination.join("other.dbf").exists());
    }

    #[cfg(unix)]
    #[test]
    fn backup_rejects_symlink_sources() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("actual.bin");
        let link = temp.path().join("linked.bin");
        fs::write(&source, b"data").unwrap();
        symlink(&source, &link).unwrap();

        assert!(backup(&link).is_err());
        assert!(!temp.path().join("linked.bin.bak").exists());
    }

    #[test]
    fn backup_names_do_not_overwrite_existing_recovery_points() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("data.bin");
        fs::write(&source, b"original").unwrap();

        let first = backup(&source).unwrap();
        fs::write(&source, b"changed").unwrap();
        let second = backup(&source).unwrap();

        assert_eq!(first.file_name().and_then(|v| v.to_str()), Some("data.bin.bak"));
        assert_eq!(second.file_name().and_then(|v| v.to_str()), Some("data.bin.bak.1"));
        assert_eq!(fs::read(first).unwrap(), b"original");
        assert_eq!(fs::read(second).unwrap(), b"changed");
        assert!(source.is_file());
    }
}

#[cfg(test)]
mod browser_path_tests {
    use super::*;

    fn request(params: Value, panel: Value) -> Request {
        Request {
            abi: 1,
            kind: "command".into(),
            id: "browser-catalog".into(),
            params,
            layers: Default::default(),
            lang: String::new(),
            panel,
        }
    }

    #[test]
    fn browser_path_reads_native_command_dialog_parameter() {
        let req = request(json!({"path":r"C:\data\roads.gpkg"}), json!({}));
        assert_eq!(browser_path(&req).as_deref(), Some(r"C:\data\roads.gpkg"));
    }

    #[test]
    fn browser_path_reads_persisted_panel_form_value_for_compatibility() {
        let req = request(json!({}), json!({"values":{"source":{"path":"/data/roads.gpkg"}}}));
        assert_eq!(browser_path(&req).as_deref(), Some("/data/roads.gpkg"));
    }

    #[test]
    fn conversion_path_reads_form_value_from_panel_values() {
        let req = request(
            json!({}),
            json!({"values":{"convert-options":{"out_path":r"C:\\data\\export.gpkg"}}}),
        );
        assert_eq!(panel_form_text(&req, "convert-options", "out_path").as_deref(), Some(r"C:\\data\\export.gpkg"));
    }

    #[test]
    fn browser_conversion_form_fields_are_supplied_by_panel_state() {
        let fields = browser_convert_fields();
        let ids: Vec<_> = fields.iter().filter_map(|field| field.get("id").and_then(Value::as_str)).collect();
        assert_eq!(ids, ["out_path", "out_table", "mode", "keep_int64", "confirm"]);
        assert_eq!(fields[0]["kind"], "text");
        assert_eq!(fields[0]["required"], true);
        assert_eq!(fields[2]["kind"], "select");
        assert_eq!(fields[3]["kind"], "checkbox");
    }

    #[test]
    fn conversion_path_diagnostic_reports_field_names_without_values() {
        let req = request(
            json!({"panel":{"convert-options":{"out_path":"C:/private/export.gpkg"}}}),
            json!({"values":{"convert-options":{"out_table":"roads"}}}),
        );
        let message = conversion_path_diagnostic(&req);
        assert!(message.contains("convert-options"));
        assert!(message.contains("out_table"));
        assert!(!message.contains("private"));
        assert!(!message.contains("export.gpkg"));
    }

    #[test]
    fn conversion_path_finds_form_field_in_wrapped_panel_values() {
        let req = request(
            json!({}),
            json!({"values":{"forms":{"convert-options":{"fields":{"out_path":"/data/export.gpkg"}}}}}),
        );
        assert_eq!(panel_form_text(&req, "convert-options", "out_path").as_deref(), Some("/data/export.gpkg"));
    }
}

#[cfg(test)]
mod browser_map_layer_tests {
    use super::*;

    #[test]
    fn map_layer_nodes_include_names_geometry_counts_and_visibility() {
        let layers = json!([
            {"id":"roads-id","name":"Roads","raster":false,"geometry":"LineString","features":42,"visible":true},
            {"id":"imagery-id","name":"Imagery","raster":true,"visible":false}
        ]);
        let (nodes, status) = map_layer_nodes(&layers);
        assert_eq!(nodes.len(), 2);
        assert_eq!(nodes[0]["id"], "layer:roads-id");
        assert_eq!(nodes[0]["label"], "Roads — LineString");
        assert_eq!(nodes[0]["count"], 42);
        assert_eq!(nodes[1]["label"], "Imagery — Raster (hidden)");
        assert!(status.contains("2 map layer(s)"));
    }

    #[test]
    fn map_layer_nodes_ignore_entries_without_ids() {
        let (nodes, status) = map_layer_nodes(&json!([{"name":"No id"}]));
        assert!(nodes.is_empty());
        assert!(status.contains("0 map layer(s)"));
    }
}
