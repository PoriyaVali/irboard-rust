//! The files profiles are made from: `resources/rules/default.*`, or the administrator's own `custom.*` beside them.

use super::yaml;
use crate::services::settings;
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, PoisonError},
    time::SystemTime,
};

/// A template as it was read: what it says, and the text itself for the clients whose files are not YAML or JSON.
#[derive(Debug)]
pub struct Template {
    pub config: Value,
    pub text: String,
}

/// The files read so far, each as it was when it had this time and this length.
type Read = HashMap<PathBuf, ((SystemTime, u64), Arc<Template>)>;

/// The administrator's own version of a template when there is one that can be read, else the one that comes with the
/// panel. `name` is without its `custom.` or `default.`.
pub fn read(name: &str) -> laravel::Result<Arc<Template>> {
    let custom = settings::rule_file_path(&format!("custom.{name}"));
    if custom.exists() {
        match read_file(&custom) {
            Ok(template) => return Ok(template),
            // PHP answers every customer with an error until the file is mended.
            Err(problem) => {
                tracing::error!(target: "irboard::profiles", file = %custom.display(), %problem, "a template cannot be read; the default one is used");
            }
        }
    }
    let default = settings::rule_file_path(&format!("default.{name}"));
    read_file(&default).map_err(|problem| laravel::Error::msg(format!("{}: {problem}", default.display())))
}

/// Whether either version of a template is there.
pub fn exists(name: &str) -> bool {
    ["custom", "default"]
        .iter()
        .any(|whose| settings::rule_file_path(&format!("{whose}.{name}")).exists())
}

/// A file, read again only when it has changed.
pub fn read_file(path: &Path) -> Result<Arc<Template>, String> {
    static READ: LazyLock<Mutex<Read>> = LazyLock::new(Mutex::default);
    let about = std::fs::metadata(path).map_err(|e| e.to_string())?;
    let stamp = (about.modified().unwrap_or(SystemTime::UNIX_EPOCH), about.len());
    let mut read = READ.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, template)) = read.get(path).filter(|(seen, _)| *seen == stamp) {
        return Ok(template.clone());
    }
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let config = match path.extension().and_then(|extension| extension.to_str()) {
        Some("yaml") => yaml::parse(&text).map_err(|e| e.to_string())?,
        Some("json") => serde_json::from_str(&text).map_err(|e| e.to_string())?,
        _ => Value::Null,
    };
    let template = Arc::new(Template { config, text });
    read.insert(path.to_owned(), (stamp, template.clone()));
    Ok(template)
}
