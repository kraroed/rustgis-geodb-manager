//! GeoPackage backend: schema work is done natively with SQLite (in place, fast);
//! reading and writing features is delegated to GDAL, which handles the geometry blobs.

use super::{
    gdal_cli::GdalCli, quote_ident, Backend, FieldInfo, FieldType, LayerInfo, WriteMode, WriteReport,
};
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

    fn write_geojson(&self, path: &Path, table: &str, fc: &Value, mode: WriteMode) -> Result<WriteReport> {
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
