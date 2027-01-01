//! The looks of the customers' page: each folder of `public/theme` with a `config.json`, which also
//! names what an administrator can set, and the page made with React.

use crate::services::settings;
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// The page made with React: no folder, nothing to set.
pub const REACT: &str = "irboard";
const DEFAULT: &str = "default";

fn folder() -> PathBuf {
    let here = Path::new("public/theme");
    if here.is_dir() {
        here.to_owned()
    } else {
        laravel::config().app.base_path.join("public/theme")
    }
}

/// What `config.json` says of a theme, by the theme's name.
pub fn all() -> BTreeMap<String, Value> {
    let mut themes = BTreeMap::from([(
        REACT.to_owned(),
        json!({
            "name": "Irboard React",
            "description": "پوستهٔ راست‌چین آیربرد",
            "version": env!("CARGO_PKG_VERSION"),
            "configs": [],
        }),
    )]);
    let folders = std::fs::read_dir(folder()).into_iter().flatten().flatten();
    for theme in folders {
        let Ok(name) = theme.file_name().into_string() else {
            continue;
        };
        let described = std::fs::read_to_string(theme.path().join("config.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .filter(|theme| theme["configs"].is_array());
        if let Some(described) = described {
            themes.insert(name, described);
        }
    }
    themes
}

/// The theme that is shown: the one chosen, as long as it is there.
pub async fn active() -> laravel::Result<String> {
    let chosen = settings::get_or("frontend_theme", DEFAULT).await?;
    let chosen = chosen.trim();
    Ok(if all().contains_key(chosen) { chosen } else { DEFAULT }.to_owned())
}

/// What can be set of a theme: what was saved, and otherwise what the theme brings along.
pub async fn values(name: &str) -> laravel::Result<Option<Map<String, Value>>> {
    let Some(theme) = all().remove(name) else {
        return Ok(None);
    };
    let saved = settings::get_or(&format!("theme_config:{name}"), "").await?;
    let saved: Map<String, Value> = serde_json::from_str(&saved).unwrap_or_default();
    Ok(Some(of_the_theme(&theme, |field, default| {
        saved.get(field).cloned().unwrap_or(default)
    })))
}

/// Save what the theme knows of `values`; whatever it does not find there is empty from now on.
pub async fn save(name: &str, values: &Map<String, Value>) -> laravel::Result<Option<Map<String, Value>>> {
    let Some(theme) = all().remove(name) else {
        return Ok(None);
    };
    let kept = of_the_theme(&theme, |field, _| {
        values.get(field).cloned().unwrap_or_else(|| json!(""))
    });
    settings::set(&format!("theme_config:{name}"), json!(kept).to_string()).await?;
    Ok(Some(kept))
}

fn of_the_theme(theme: &Value, value: impl Fn(&str, Value) -> Value) -> Map<String, Value> {
    let fields = theme["configs"].as_array().into_iter().flatten();
    fields
        .filter_map(|field| {
            let name = field["field_name"].as_str()?;
            let default = field.get("default_value").cloned().unwrap_or_else(|| json!(""));
            Some((name.to_owned(), value(name, default)))
        })
        .collect()
}
