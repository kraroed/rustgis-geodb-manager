//! End-to-end tests: run the built plugin binary the way RustGIS does (one JSON request on
//! stdin, JSON lines back on stdout) against throwaway GeoPackages.
//!
//! Tests that need GDAL skip themselves when it is not installed, unless REQUIRE_GDAL=1
//! (the CI workflow sets that on Linux and macOS so a missing GDAL cannot hide a failure).

use rusqlite::Connection;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Runs the plugin on one request, answers host calls with canned replies, and returns the
/// final `{"ok": ...}` or `{"error": ...}` line.
fn run(request: Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_plugin"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("the plugin binary starts");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    writeln!(stdin, "{request}").unwrap();
    stdin.flush().unwrap();

    let mut last = Value::Null;
    loop {
        let mut line = String::new();
        if stdout.read_line(&mut line).unwrap() == 0 {
            break;
        }
        let v: Value = serde_json::from_str(&line).expect("the plugin only writes JSON lines");
        if let Some(call) = v.get("call") {
            let reply = match call["op"].as_str() {
                Some("host.layers") => json!({ "ok": [] }),
                _ => json!({ "ok": null }),
            };
            writeln!(stdin, "{reply}").unwrap();
            stdin.flush().unwrap();
            continue;
        }
        if v.get("ok").is_some() || v.get("error").is_some() {
            last = v;
            break;
        }
        // progress and log lines are ignored
    }
    drop(stdin);
    child.wait().unwrap();
    last
}

fn tool(id: &str, params: Value) -> Value {
    tool_with_layers(id, params, json!({}))
}

fn tool_with_layers(id: &str, params: Value, layers: Value) -> Value {
    run(json!({ "abi": 1, "kind": "tool", "id": id, "params": params, "layers": layers }))
}

fn messages(resp: &Value) -> Vec<String> {
    resp["ok"]["messages"]
        .as_array()
        .unwrap_or_else(|| panic!("expected a successful result, got {resp}"))
        .iter()
        .map(|m| m.as_str().unwrap().to_string())
        .collect()
}

fn error_text(resp: &Value) -> String {
    resp["error"]
        .as_str()
        .unwrap_or_else(|| panic!("expected an error, got {resp}"))
        .to_string()
}

fn has_line(msgs: &[String], needle: &str) -> bool {
    msgs.iter().any(|m| m.contains(needle))
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// A minimal valid-enough GeoPackage: the two metadata tables the plugin reads plus one
/// feature table with a key, a geometry column and two attributes.
fn make_gpkg(path: &Path) {
    let c = Connection::open(path).unwrap();
    c.execute_batch(
        "CREATE TABLE gpkg_contents (
             table_name TEXT NOT NULL PRIMARY KEY, data_type TEXT NOT NULL, identifier TEXT,
             description TEXT DEFAULT '', last_change DATETIME, min_x DOUBLE, min_y DOUBLE,
             max_x DOUBLE, max_y DOUBLE, srs_id INTEGER);
         CREATE TABLE gpkg_geometry_columns (
             table_name TEXT NOT NULL, column_name TEXT NOT NULL, geometry_type_name TEXT NOT NULL,
             srs_id INTEGER NOT NULL, z TINYINT NOT NULL, m TINYINT NOT NULL);
         CREATE TABLE buildings (
             fid INTEGER PRIMARY KEY AUTOINCREMENT, geom BLOB, name TEXT, height REAL);
         INSERT INTO gpkg_contents (table_name, data_type) VALUES ('buildings', 'features');
         INSERT INTO gpkg_geometry_columns VALUES ('buildings', 'geom', 'POLYGON', 4326, 0, 0);
         INSERT INTO buildings (name, height) VALUES ('a', 1.5), ('b', 2.5);",
    )
    .unwrap();
}

fn gdal_available() -> bool {
    Command::new("ogr2ogr")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn need_gdal() -> bool {
    if gdal_available() {
        return true;
    }
    if std::env::var("REQUIRE_GDAL").as_deref() == Ok("1") {
        panic!("REQUIRE_GDAL=1 but ogr2ogr was not found on PATH");
    }
    eprintln!("skipping: GDAL is not installed");
    false
}

// ------------------------------------------------------ browser panel values

fn browser_catalog(request: Value) -> Value {
    run(request)
}

fn assert_browser_catalog_loaded(resp: &Value) {
    let status = resp["ok"]["panel"]["items"]["catalog-status"]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("expected catalog status, got {resp}"));
    assert!(status.contains("Found 1 feature layer(s)"), "{status}");
    assert!(resp["ok"]["panel"]["items"]["catalog"]["nodes"][0]["children"][0]["label"]
        .as_str().unwrap().starts_with("buildings"), "{resp}");
}

#[test]
fn browser_catalog_reads_canonical_nested_panel_form_value() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("test.gpkg");
    make_gpkg(&db);
    let resp = browser_catalog(json!({
        "abi": 1, "kind": "command", "id": "browser-catalog", "params": {},
        "panel": {"values": {"source": {"path": s(&db)}}}
    }));
    assert_browser_catalog_loaded(&resp);
}

#[test]
fn browser_catalog_reads_panel_values_in_command_params() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("test.gpkg");
    make_gpkg(&db);
    let resp = browser_catalog(json!({
        "abi": 1, "kind": "command", "id": "browser-catalog",
        "params": {"panel": {"source": {"path": s(&db)}}}
    }));
    assert_browser_catalog_loaded(&resp);
}

#[test]
fn browser_catalog_reads_flattened_form_parameters() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("test.gpkg");
    make_gpkg(&db);
    let resp = browser_catalog(json!({
        "abi": 1, "kind": "command", "id": "browser-catalog",
        "params": {"source": {"path": s(&db)}}
    }));
    assert_browser_catalog_loaded(&resp);
}

// ---------------------------------------------------------------- protocol

#[test]
fn status_command_talks_to_the_host() {
    let resp = run(json!({ "abi": 1, "kind": "command", "id": "status", "params": {} }));
    assert_eq!(resp["ok"]["layers"], 0, "{resp}");
    // GDAL may or may not be installed here; the report must say one or the other.
    assert!(resp["ok"].get("gdal").is_some() && resp["ok"].get("gdal_error").is_some(), "{resp}");
}

#[test]
fn unknown_tool_is_an_error_not_a_crash() {
    let resp = tool("no-such-tool", json!({}));
    assert!(error_text(&resp).contains("unknown"), "{resp}");
}

#[test]
fn wrong_abi_is_refused() {
    let resp = run(json!({ "abi": 2, "kind": "tool", "id": "inspect", "params": {} }));
    assert!(error_text(&resp).contains("ABI"), "{resp}");
}

#[test]
fn missing_parameter_is_reported() {
    let resp = tool("inspect", json!({}));
    assert!(error_text(&resp).contains("select a source file or enter a File Geodatabase folder path"), "{resp}");
}

#[test]
fn nonexistent_path_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let resp = tool("inspect", json!({ "path": s(&dir.path().join("nope.gpkg")) }));
    assert!(error_text(&resp).contains("does not exist"), "{resp}");
}

// ------------------------------------------------- GeoPackage (native, no GDAL)

#[test]
fn inspect_lists_layer_geometry_count_and_fields() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("test.gpkg");
    make_gpkg(&db);

    let msgs = messages(&tool("inspect", json!({ "path": s(&db) })));
    assert!(has_line(&msgs, "buildings [POLYGON] 2 features"), "{msgs:?}");
    assert!(has_line(&msgs, "name : TEXT"), "{msgs:?}");
    assert!(has_line(&msgs, "height : REAL"), "{msgs:?}");
}

#[test]
fn add_rename_and_drop_field_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("test.gpkg");
    make_gpkg(&db);
    let path = s(&db);

    messages(&tool("add-field", json!({ "path": path, "table": "buildings", "field": "owner", "type": "text" })));
    assert!(has_line(&messages(&tool("inspect", json!({ "path": path }))), "owner : TEXT"));

    messages(&tool("rename-field", json!({ "path": path, "table": "buildings", "field": "owner", "new_name": "owner_name" })));
    let msgs = messages(&tool("inspect", json!({ "path": path })));
    assert!(has_line(&msgs, "owner_name : TEXT") && !has_line(&msgs, "owner : TEXT"), "{msgs:?}");

    // Dropping needs the confirm box...
    let refused = tool("drop-field", json!({ "path": path, "table": "buildings", "field": "owner_name" }));
    assert!(error_text(&refused).contains("Confirm delete"), "{refused}");
    // ...and makes a backup first.
    messages(&tool("drop-field", json!({ "path": path, "table": "buildings", "field": "owner_name", "confirm": true })));
    assert!(dir.path().join("test.gpkg.bak").exists(), "no backup was written");
    assert!(!has_line(&messages(&tool("inspect", json!({ "path": path }))), "owner_name"));
}

#[test]
fn geometry_and_key_columns_cannot_be_changed() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("test.gpkg");
    make_gpkg(&db);
    let path = s(&db);

    let r = tool("rename-field", json!({ "path": path, "table": "buildings", "field": "geom", "new_name": "g" }));
    assert!(error_text(&r).contains("geometry column"), "{r}");
    let r = tool("drop-field", json!({ "path": path, "table": "buildings", "field": "fid", "confirm": true }));
    assert!(error_text(&r).contains("primary key"), "{r}");
}

#[test]
fn duplicate_and_unknown_names_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("test.gpkg");
    make_gpkg(&db);
    let path = s(&db);

    let r = tool("add-field", json!({ "path": path, "table": "buildings", "field": "NAME", "type": "text" }));
    assert!(error_text(&r).contains("already has"), "{r}");
    let r = tool("add-field", json!({ "path": path, "table": "nope", "field": "x", "type": "text" }));
    assert!(error_text(&r).contains("not a layer or table"), "{r}");
    let r = tool("rename-field", json!({ "path": path, "table": "buildings", "field": "missing", "new_name": "x" }));
    assert!(error_text(&r).contains("no field"), "{r}");
}

#[test]
fn awkward_names_are_quoted_not_executed() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("test.gpkg");
    make_gpkg(&db);
    let path = s(&db);

    let nasty = r#"x"; DROP TABLE buildings; --"#;
    messages(&tool("add-field", json!({ "path": path, "table": "buildings", "field": nasty, "type": "text" })));
    let msgs = messages(&tool("inspect", json!({ "path": path })));
    assert!(has_line(&msgs, "buildings [POLYGON] 2 features"), "table must survive: {msgs:?}");
}

#[test]
fn geopackage_backup_includes_uncheckpointed_wal_data_and_never_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("test.gpkg");
    make_gpkg(&db);

    // Keep a writer connection open with autocheckpoint disabled so the committed row
    // remains in the WAL when the plugin creates its recovery snapshot.
    let live = Connection::open(&db).unwrap();
    let journal_mode: String = live.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0)).unwrap();
    assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
    live.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
    live.execute_batch("CREATE TABLE wal_probe (value TEXT); INSERT INTO wal_probe VALUES ('committed-in-wal');")
        .unwrap();

    let first = messages(&tool(
        "drop-field",
        json!({ "path": s(&db), "table": "buildings", "field": "height", "confirm": true }),
    ));
    assert!(has_line(&first, "test.gpkg.bak"), "{first:?}");
    let backup = dir.path().join("test.gpkg.bak");
    let snapshot = Connection::open(&backup).unwrap();
    let value: String = snapshot.query_row("SELECT value FROM wal_probe", [], |row| row.get(0)).unwrap();
    assert_eq!(value, "committed-in-wal");
    drop(snapshot);

    // A second destructive operation must preserve the first recovery point.
    messages(&tool(
        "add-field",
        json!({ "path": s(&db), "table": "buildings", "field": "temporary", "type": "text" }),
    ));
    let second = messages(&tool(
        "drop-field",
        json!({ "path": s(&db), "table": "buildings", "field": "temporary", "confirm": true }),
    ));
    assert!(has_line(&second, "test.gpkg.bak.1"), "{second:?}");

    let original: i64 = Connection::open(&backup).unwrap()
        .query_row("SELECT COUNT(*) FROM pragma_table_info('buildings') WHERE name = 'height'", [], |row| row.get(0))
        .unwrap();
    assert_eq!(original, 1, "the first backup must remain unchanged");
    drop(live);
}

// ------------------------------------------------------------- needs GDAL

fn point_collection(props: &[Value]) -> Value {
    let features: Vec<Value> = props
        .iter()
        .enumerate()
        .map(|(i, p)| {
            json!({ "type": "Feature", "properties": p,
                    "geometry": { "type": "Point", "coordinates": [i as f64, i as f64 + 1.0] } })
        })
        .collect();
    json!({ "type": "FeatureCollection", "features": features })
}

#[test]
fn write_layer_creates_a_geopackage_layer() {
    if !need_gdal() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.gpkg");
    let fc = point_collection(&[json!({ "name": "a" }), json!({ "name": "b" })]);

    let resp = tool_with_layers(
        "write-layer",
        json!({ "input": "pts", "path": s(&out), "table": "pts", "mode": "create" }),
        json!({ "pts": fc }),
    );
    messages(&resp);

    let msgs = messages(&tool("inspect", json!({ "path": s(&out) })));
    assert!(has_line(&msgs, "pts [") && has_line(&msgs, "2 features"), "{msgs:?}");
}

#[test]
fn replace_needs_confirmation() {
    if !need_gdal() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.gpkg");
    let fc = point_collection(&[json!({ "name": "a" })]);
    let params = json!({ "input": "pts", "path": s(&out), "table": "pts", "mode": "replace" });

    let r = tool_with_layers("write-layer", params, json!({ "pts": fc }));
    assert!(error_text(&r).contains("Confirm replace"), "{r}");
}

/// The regression behind two real failures: Esri-origin data has SHAPE and OBJECTID
/// attributes, and a File Geodatabase reserves both names.
#[test]
fn convert_to_file_geodatabase_renames_reserved_fields() {
    if !need_gdal() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let geojson = dir.path().join("in.geojson");
    let src = dir.path().join("src.gpkg");
    let dest = dir.path().join("out.gdb");

    let fc = point_collection(&[
        json!({ "OBJECTID": 101, "SHAPE": "x", "name": "a" }),
        json!({ "OBJECTID": 102, "SHAPE": "y", "name": "b" }),
    ]);
    std::fs::write(&geojson, fc.to_string()).unwrap();
    let made = Command::new("ogr2ogr")
        .args(["-f", "GPKG"])
        .arg(&src)
        .arg(&geojson)
        .args(["-nln", "Buildings"])
        .output()
        .unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));

    let resp = tool(
        "convert",
        json!({ "path": s(&src), "layer": "Buildings", "out_path": s(&dest), "mode": "create" }),
    );
    let msgs = messages(&resp);
    assert!(has_line(&msgs, "Renamed field OBJECTID to OBJECTID_src"), "{msgs:?}");
    assert!(has_line(&msgs, "Renamed field SHAPE to SHAPE_src"), "{msgs:?}");

    let inspected = messages(&tool("inspect", json!({ "path": s(&dest) })));
    assert!(has_line(&inspected, "OBJECTID_src") && has_line(&inspected, "SHAPE_src"), "{inspected:?}");
    assert!(has_line(&inspected, "name"), "{inspected:?}");
}

#[test]
fn convert_geopackage_to_geopackage_keeps_field_types() {
    if !need_gdal() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let geojson = dir.path().join("in.geojson");
    let src = dir.path().join("src.gpkg");
    let dest = dir.path().join("copy.gpkg");

    let fc = point_collection(&[json!({ "count": 7, "ratio": 0.5, "name": "a" })]);
    std::fs::write(&geojson, fc.to_string()).unwrap();
    let made = Command::new("ogr2ogr")
        .args(["-f", "GPKG"])
        .arg(&src)
        .arg(&geojson)
        .args(["-nln", "pts"])
        .output()
        .unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));

    messages(&tool(
        "convert",
        json!({ "path": s(&src), "layer": "pts", "out_path": s(&dest), "mode": "create" }),
    ));
    let before = messages(&tool("inspect", json!({ "path": s(&src) })));
    let after = messages(&tool("inspect", json!({ "path": s(&dest) })));
    let fields = |m: &[String]| -> Vec<String> {
        m.iter().filter(|l| l.starts_with("    ")).cloned().collect()
    };
    assert_eq!(fields(&before), fields(&after), "field types changed in the copy");
}


/// Builds a small GDAL-readable source dataset with known attributes and feature count.
fn make_gdal_source(dir: &Path, layer: &str) -> PathBuf {
    let geojson = dir.join("source.geojson");
    let source = dir.join("source.gpkg");
    let fc = point_collection(&[
        json!({ "name": "north", "rank": 1 }),
        json!({ "name": "south", "rank": 2 }),
    ]);
    std::fs::write(&geojson, fc.to_string()).unwrap();
    let made = Command::new("ogr2ogr")
        .args(["-f", "GPKG"])
        .arg(&source)
        .arg(&geojson)
        .args(["-nln", layer])
        .output()
        .unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    source
}

#[test]
fn convert_geopackage_to_shapefile_preserves_features_and_attributes() {
    if !need_gdal() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let source = make_gdal_source(dir.path(), "points");
    let dest = dir.path().join("roads.shp");

    let converted = messages(&tool(
        "convert",
        json!({
            "path": s(&source),
            "layer": "points",
            "out_path": s(&dest),
            "out_table": "roads",
            "mode": "create"
        }),
    ));
    assert!(has_line(&converted, "Copied 2 feature(s)"), "{converted:?}");
    assert!(dest.is_file(), "Shapefile was not created");

    let inspected = messages(&tool("inspect", json!({ "path": s(&dest) })));
    assert!(has_line(&inspected, "roads [Point] 2 features"), "{inspected:?}");
    assert!(has_line(&inspected, "name"), "{inspected:?}");
    assert!(has_line(&inspected, "rank"), "{inspected:?}");
}

#[test]
fn convert_geopackage_to_flatgeobuf_preserves_features_and_attributes() {
    if !need_gdal() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let source = make_gdal_source(dir.path(), "points");
    let dest = dir.path().join("points.fgb");

    let converted = messages(&tool(
        "convert",
        json!({
            "path": s(&source),
            "layer": "points",
            "out_path": s(&dest),
            "out_table": "points_copy",
            "mode": "create"
        }),
    ));
    assert!(has_line(&converted, "Copied 2 feature(s)"), "{converted:?}");
    assert!(dest.is_file(), "FlatGeobuf was not created");

    let inspected = messages(&tool("inspect", json!({ "path": s(&dest) })));
    assert!(has_line(&inspected, "points_copy [Point] 2 features"), "{inspected:?}");
    assert!(has_line(&inspected, "name"), "{inspected:?}");
    assert!(has_line(&inspected, "rank"), "{inspected:?}");
}
