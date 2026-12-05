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

/// What a write did: how many features, plus anything the user should be told about
/// (for example a field that had to be renamed).
#[derive(Debug, Clone, Default)]
pub struct WriteReport {
    pub features: usize,
    pub notes: Vec<String>,
}

pub trait Backend {
    fn name(&self) -> &'static str;
    fn list_layers(&self, path: &Path) -> Result<Vec<LayerInfo>>;
    /// The layer as a GeoJSON FeatureCollection in EPSG:4326.
    fn load_geojson(&self, path: &Path, layer: &str) -> Result<Value>;
    /// Writes a FeatureCollection.
    fn write_geojson(&self, path: &Path, table: &str, fc: &Value, mode: WriteMode) -> Result<WriteReport>;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_are_quoted_and_inner_quotes_doubled() {
        assert_eq!(quote_ident("plain"), "\"plain\"");
        assert_eq!(quote_ident("a\"b"), "\"a\"\"b\"");
    }

    #[test]
    fn empty_or_control_character_names_are_rejected() {
        assert!(validate_name("field", "").is_err());
        assert!(validate_name("field", "   ").is_err());
        assert!(validate_name("field", "a\nb").is_err());
        assert!(validate_name("field", "owner name").is_ok());
    }

    #[test]
    fn field_types_and_modes_parse() {
        assert_eq!(FieldType::parse(" Integer ").unwrap(), FieldType::Integer);
        assert!(FieldType::parse("blob").is_err());
        assert_eq!(WriteMode::parse("REPLACE").unwrap(), WriteMode::Replace);
        assert!(WriteMode::parse("merge").is_err());
    }
}
