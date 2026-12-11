use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThemeDef {
    pub id: String,
    pub name: String,
    pub colors: HashMap<String, String>,
}

const DEFAULT_THEMES: &[(&str, &str)] = &[
    (
        "cosmic-dark.xml",
        r#"<?xml version="1.0" encoding="UTF-8"?>
<theme name="COSMIC Dark">
  <color key="window_bg">#06041b</color>
  <color key="view_bg">#0f0e27</color>
  <color key="card_bg">#16152f</color>
  <color key="elevated_bg">#1a1a35</color>
  <color key="hover_bg">#232245</color>
  <color key="border">#2d2c3e</color>
  <color key="fg">#e7e7e7</color>
  <color key="fg_muted">#a6a5bf</color>
  <color key="accent">#ffffff</color>
  <color key="accent_fg">#06041b</color>
  <color key="success">#5edb8c</color>
  <color key="warning">#ffa37d</color>
  <color key="error">#ffa09a</color>
</theme>
"#,
    ),
    (
        "amoled-black.xml",
        r#"<?xml version="1.0" encoding="UTF-8"?>
<theme name="AMOLED Black">
  <color key="window_bg">#000000</color>
  <color key="view_bg">#0a0a0e</color>
  <color key="card_bg">#121218</color>
  <color key="elevated_bg">#1b1b24</color>
  <color key="hover_bg">#252532</color>
  <color key="border">#262633</color>
  <color key="fg">#f2f2f7</color>
  <color key="fg_muted">#8e8ea3</color>
  <color key="accent">#ffffff</color>
  <color key="accent_fg">#000000</color>
  <color key="success">#4ade80</color>
  <color key="warning">#fbbf24</color>
  <color key="error">#f87171</color>
</theme>
"#,
    ),
    (
        "midnight-blue.xml",
        r#"<?xml version="1.0" encoding="UTF-8"?>
<theme name="Midnight Blue">
  <color key="window_bg">#0b1120</color>
  <color key="view_bg">#111827</color>
  <color key="card_bg">#1e293b</color>
  <color key="elevated_bg">#273449</color>
  <color key="hover_bg">#334155</color>
  <color key="border">#334155</color>
  <color key="fg">#f1f5f9</color>
  <color key="fg_muted">#94a3b8</color>
  <color key="accent">#38bdf8</color>
  <color key="accent_fg">#082f49</color>
  <color key="success">#4ade80</color>
  <color key="warning">#fbbf24</color>
  <color key="error">#fb7185</color>
</theme>
"#,
    ),
    (
        "catppuccin-mocha.xml",
        r#"<?xml version="1.0" encoding="UTF-8"?>
<theme name="Catppuccin Mocha">
  <color key="window_bg">#11111b</color>
  <color key="view_bg">#181825</color>
  <color key="card_bg">#1e1e2e</color>
  <color key="elevated_bg">#313244</color>
  <color key="hover_bg">#45475a</color>
  <color key="border">#313244</color>
  <color key="fg">#cdd6f4</color>
  <color key="fg_muted">#a6adc8</color>
  <color key="accent">#cba6f7</color>
  <color key="accent_fg">#11111b</color>
  <color key="success">#a6e3a1</color>
  <color key="warning">#fab387</color>
  <color key="error">#f38ba8</color>
</theme>
"#,
    ),
    (
        "cosmic-light.xml",
        r#"<?xml version="1.0" encoding="UTF-8"?>
<theme name="COSMIC Light">
  <color key="window_bg">#f5f5f8</color>
  <color key="view_bg">#ebebf0</color>
  <color key="card_bg">#ffffff</color>
  <color key="elevated_bg">#e4e4ec</color>
  <color key="hover_bg">#d9d9e6</color>
  <color key="border">#d4d4e0</color>
  <color key="fg">#141422</color>
  <color key="fg_muted">#5a5a72</color>
  <color key="accent">#06041b</color>
  <color key="accent_fg">#ffffff</color>
  <color key="success">#16a34a</color>
  <color key="warning">#d97706</color>
  <color key="error">#dc2626</color>
</theme>
"#,
    ),
];

fn themes_dir_path() -> Result<PathBuf, String> {
    let base = dirs_config_dir()?;
    Ok(base.join("rquickshare").join("themes"))
}

fn dirs_config_dir() -> Result<PathBuf, String> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            return Ok(PathBuf::from(xdg));
        }
    }
    let home = std::env::var("HOME").map_err(|e| format!("HOME not set: {}", e))?;
    Ok(PathBuf::from(home).join(".config"))
}

fn ensure_default_themes(dir: &PathBuf) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("Failed to create themes dir: {}", e))?;
    let has_xml = fs::read_dir(dir)
        .map_err(|e| format!("Failed to read themes dir: {}", e))?
        .filter_map(|e| e.ok())
        .any(|e| {
            e.path()
                .extension()
                .and_then(|s| s.to_str())
                .map(|ext| ext.eq_ignore_ascii_case("xml"))
                .unwrap_or(false)
        });

    if !has_xml {
        for (filename, content) in DEFAULT_THEMES {
            let p = dir.join(filename);
            if !p.exists() {
                let _ = fs::write(p, content);
            }
        }
    }
    Ok(())
}

fn extract_attr(tag: &str, attr: &str) -> Option<String> {
    let needle = format!("{}=\"", attr);
    let start = tag.find(&needle)? + needle.len();
    let rest = &tag[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn parse_theme_xml(id: String, xml: &str) -> Option<ThemeDef> {
    let mut name = id.clone();
    if let Some(theme_start) = xml.find("<theme") {
        if let Some(tag_end) = xml[theme_start..].find('>') {
            let tag = &xml[theme_start..theme_start + tag_end];
            if let Some(n) = extract_attr(tag, "name") {
                if !n.trim().is_empty() {
                    name = n;
                }
            }
        }
    }

    let mut colors = HashMap::new();
    let mut cursor = xml;
    while let Some(pos) = cursor.find("<color") {
        let after = &cursor[pos..];
        let Some(open_end) = after.find('>') else {
            break;
        };
        let open_tag = &after[..open_end];
        let content_start = &after[open_end + 1..];
        let Some(close_pos) = content_start.find("</color>") else {
            break;
        };
        let value = content_start[..close_pos].trim().to_string();
        if let Some(key) = extract_attr(open_tag, "key") {
            if !key.is_empty() && !value.is_empty() {
                colors.insert(key, value);
            }
        }
        cursor = &content_start[close_pos + "</color>".len()..];
    }

    if colors.is_empty() {
        return None;
    }

    Some(ThemeDef { id, name, colors })
}

#[tauri::command]
pub fn list_themes() -> Result<Vec<ThemeDef>, String> {
    let dir = themes_dir_path()?;
    ensure_default_themes(&dir)?;

    let mut themes = Vec::new();
    let entries = fs::read_dir(&dir).map_err(|e| format!("Failed to read themes dir: {}", e))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .extension()
            .and_then(|s| s.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("xml"))
            .unwrap_or(false)
        {
            let id = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("theme")
                .to_string();
            if let Ok(xml) = fs::read_to_string(&path) {
                if let Some(parsed) = parse_theme_xml(id, &xml) {
                    themes.push(parsed);
                }
            }
        }
    }

    themes.sort_by(|a, b| {
        if a.id == "cosmic-dark" {
            std::cmp::Ordering::Less
        } else if b.id == "cosmic-dark" {
            std::cmp::Ordering::Greater
        } else {
            a.name.to_lowercase().cmp(&b.name.to_lowercase())
        }
    });

    Ok(themes)
}

#[tauri::command]
pub fn get_themes_dir() -> Result<String, String> {
    let dir = themes_dir_path()?;
    ensure_default_themes(&dir)?;
    Ok(dir.to_string_lossy().to_string())
}
