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
    /// Panel widget values supplied by RustGIS for panel commands.
    #[serde(default)]
    pub panel: Value,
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
