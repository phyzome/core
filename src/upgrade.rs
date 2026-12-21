//! The `upgrade` command's two entry points, stubbed for 0.7.0's skeleton:
//! both refuse without contacting anything, spawning anything, or reading
//! any file or environment variable.

use serde_json::Value;

pub fn check() -> Result<Value, String> {
    Err("upgrade --check is not built yet in this development build".to_string())
}

pub fn run(version: Option<&str>) -> Result<Value, String> {
    match version {
        None => Err("upgrade is not built yet in this development build".to_string()),
        Some(_) => Err("upgrade VERSION is not built yet in this development build".to_string()),
    }
}
