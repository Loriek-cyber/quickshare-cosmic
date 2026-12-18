use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThemeDef {
    pub id: String,
    pub name: String,
    pub light: HashMap<String, String>,
    pub dark: HashMap<String, String>,
}

const DEFAULT_THEMES: &[(&str, &str)] = &[
    (
        "default.xml",
        r##"<?xml version="1.0" encoding="UTF-8"?>
<theme name="Default">
  <light>
    <color key="bg_window">#ffffff</color>
    <color key="bg_titlebar">#fafafa</color>
    <color key="bg_sidebar">#f5f5f5</color>
    <color key="bg_surface">#fafafa</color>
    <color key="bg_surface_elevated">#ffffff</color>
    <color key="bg_control">#eeeeee</color>
    <color key="bg_control_active">#ffffff</color>
    <color key="bg_nav_active">#e5e5e5</color>
    <color key="bg_icon_badge">#eeeeee</color>
    <color key="bg_icon_badge_active">#1c1c1c</color>
    <color key="bg_input">#f9f9f9</color>
    <color key="border">#dedede</color>
    <color key="border_subtle">#dbdbdb</color>
    <color key="border_strong">#3a3a3a</color>
    <color key="border_input">#737373</color>
    <color key="border_ghost">#d6d6d6</color>
    <color key="text_primary">#171717</color>
    <color key="text_secondary">#565656</color>
    <color key="text_muted">#575757</color>
    <color key="text_subtle">#4f4f4f</color>
    <color key="text_ghost">#525252</color>
    <color key="btn_primary_bg">#1c1c1c</color>
    <color key="btn_primary_text">#ffffff</color>
    <color key="btn_primary_hover">#2c2c2c</color>
    <color key="btn_secondary_bg">#ffffff</color>
    <color key="btn_secondary_hover">#f5f5f5</color>
    <color key="btn_secondary_text">#171717</color>
    <color key="btn_modal_cancel_bg">#fafafa</color>
    <color key="progress_track">#e0e0e0</color>
    <color key="progress_fill">#1c1c1c</color>
  </light>
  <dark>
    <color key="bg_window">#101010</color>
    <color key="bg_titlebar">#181818</color>
    <color key="bg_sidebar">#141414</color>
    <color key="bg_surface">#181818</color>
    <color key="bg_surface_elevated">#1c1c1c</color>
    <color key="bg_control">#232323</color>
    <color key="bg_control_active">#393939</color>
    <color key="bg_nav_active">#363636</color>
    <color key="bg_icon_badge">#242424</color>
    <color key="bg_icon_badge_active">#f2f2f2</color>
    <color key="bg_input">#121212</color>
    <color key="border">#353535</color>
    <color key="border_subtle">#4d4d4d</color>
    <color key="border_strong">#b0b0b0</color>
    <color key="border_input">#8c8c8c</color>
    <color key="border_ghost">#414141</color>
    <color key="text_primary">#f5f5f5</color>
    <color key="text_secondary">#acacac</color>
    <color key="text_muted">#ababab</color>
    <color key="text_subtle">#b1b1b1</color>
    <color key="text_ghost">#b0b0b0</color>
    <color key="btn_primary_bg">#f2f2f2</color>
    <color key="btn_primary_text">#171717</color>
    <color key="btn_primary_hover">#ffffff</color>
    <color key="btn_secondary_bg">#1c1c1c</color>
    <color key="btn_secondary_hover">#242424</color>
    <color key="btn_secondary_text">#f5f5f5</color>
    <color key="btn_modal_cancel_bg">#242424</color>
    <color key="progress_track">#3e3e3e</color>
    <color key="progress_fill">#f2f2f2</color>
  </dark>
</theme>
"##,
    ),
    (
        "cosmic.xml",
        r##"<?xml version="1.0" encoding="UTF-8"?>
<theme name="COSMIC">
  <light>
    <color key="bg_window">#f4f4fa</color>
    <color key="bg_titlebar">#ececf5</color>
    <color key="bg_sidebar">#eaeaf4</color>
    <color key="bg_surface">#f9f9fd</color>
    <color key="bg_surface_elevated">#ffffff</color>
    <color key="bg_control">#e4e4f0</color>
    <color key="bg_control_active">#ffffff</color>
    <color key="bg_nav_active">#dcdcec</color>
    <color key="bg_icon_badge">#e6e6f2</color>
    <color key="bg_icon_badge_active">#1b1846</color>
    <color key="bg_input">#f7f7fc</color>
    <color key="border">#d4d4e4</color>
    <color key="border_subtle">#c9c9dc</color>
    <color key="border_strong">#4338ca</color>
    <color key="border_input">#7c7c9a</color>
    <color key="border_ghost">#cccce0</color>
    <color key="text_primary">#14142b</color>
    <color key="text_secondary">#525270</color>
    <color key="text_muted">#5d5d7a</color>
    <color key="text_subtle">#4b4b68</color>
    <color key="text_ghost">#525270</color>
    <color key="btn_primary_bg">#4338ca</color>
    <color key="btn_primary_text">#ffffff</color>
    <color key="btn_primary_hover">#3730a3</color>
    <color key="btn_secondary_bg">#ffffff</color>
    <color key="btn_secondary_hover">#f0f0f8</color>
    <color key="btn_secondary_text">#14142b</color>
    <color key="btn_modal_cancel_bg">#f4f4fa</color>
    <color key="progress_track">#dcdcec</color>
    <color key="progress_fill">#4338ca</color>
  </light>
  <dark>
    <color key="bg_window">#08071a</color>
    <color key="bg_titlebar">#100e29</color>
    <color key="bg_sidebar">#0d0b22</color>
    <color key="bg_surface">#141230</color>
    <color key="bg_surface_elevated">#1b183d</color>
    <color key="bg_control">#23204a</color>
    <color key="bg_control_active">#34306b</color>
    <color key="bg_nav_active">#2d295e</color>
    <color key="bg_icon_badge">#23204a</color>
    <color key="bg_icon_badge_active">#e0e7ff</color>
    <color key="bg_input">#0f0d26</color>
    <color key="border">#2e2b54</color>
    <color key="border_subtle">#403c6e</color>
    <color key="border_strong">#818cf8</color>
    <color key="border_input">#6366f1</color>
    <color key="border_ghost">#363262</color>
    <color key="text_primary">#eef0ff</color>
    <color key="text_secondary">#a5a8cc</color>
    <color key="text_muted">#9497bd</color>
    <color key="text_subtle">#b0b3d6</color>
    <color key="text_ghost">#a5a8cc</color>
    <color key="btn_primary_bg">#6366f1</color>
    <color key="btn_primary_text">#ffffff</color>
    <color key="btn_primary_hover">#818cf8</color>
    <color key="btn_secondary_bg">#1b183d</color>
    <color key="btn_secondary_hover">#262252</color>
    <color key="btn_secondary_text">#eef0ff</color>
    <color key="btn_modal_cancel_bg">#1b183d</color>
    <color key="progress_track">#2e2b54</color>
    <color key="progress_fill">#818cf8</color>
  </dark>
</theme>
"##,
    ),
    (
        "amoled.xml",
        r##"<?xml version="1.0" encoding="UTF-8"?>
<theme name="AMOLED">
  <light>
    <color key="bg_window">#ffffff</color>
    <color key="bg_titlebar">#ffffff</color>
    <color key="bg_sidebar">#f8f8f8</color>
    <color key="bg_surface">#ffffff</color>
    <color key="bg_surface_elevated">#ffffff</color>
    <color key="bg_control">#f0f0f0</color>
    <color key="bg_control_active">#ffffff</color>
    <color key="bg_nav_active">#e8e8e8</color>
    <color key="bg_icon_badge">#f0f0f0</color>
    <color key="bg_icon_badge_active">#000000</color>
    <color key="bg_input">#fafafa</color>
    <color key="border">#e2e2e2</color>
    <color key="border_subtle">#d8d8d8</color>
    <color key="border_strong">#000000</color>
    <color key="border_input">#555555</color>
    <color key="border_ghost">#d8d8d8</color>
    <color key="text_primary">#000000</color>
    <color key="text_secondary">#525252</color>
    <color key="text_muted">#5c5c5c</color>
    <color key="text_subtle">#444444</color>
    <color key="text_ghost">#525252</color>
    <color key="btn_primary_bg">#000000</color>
    <color key="btn_primary_text">#ffffff</color>
    <color key="btn_primary_hover">#222222</color>
    <color key="btn_secondary_bg">#ffffff</color>
    <color key="btn_secondary_hover">#f5f5f5</color>
    <color key="btn_secondary_text">#000000</color>
    <color key="btn_modal_cancel_bg">#fafafa</color>
    <color key="progress_track">#e5e5e5</color>
    <color key="progress_fill">#000000</color>
  </light>
  <dark>
    <color key="bg_window">#000000</color>
    <color key="bg_titlebar">#050507</color>
    <color key="bg_sidebar">#000000</color>
    <color key="bg_surface">#0a0a0d</color>
    <color key="bg_surface_elevated">#121217</color>
    <color key="bg_control">#18181f</color>
    <color key="bg_control_active">#282833</color>
    <color key="bg_nav_active">#1e1e27</color>
    <color key="bg_icon_badge">#18181f</color>
    <color key="bg_icon_badge_active">#ffffff</color>
    <color key="bg_input">#08080b</color>
    <color key="border">#22222c</color>
    <color key="border_subtle">#323240</color>
    <color key="border_strong">#ffffff</color>
    <color key="border_input">#7a7a8c</color>
    <color key="border_ghost">#2c2c38</color>
    <color key="text_primary">#ffffff</color>
    <color key="text_secondary">#9c9cb0</color>
    <color key="text_muted">#8e8ea3</color>
    <color key="text_subtle">#b0b0c2</color>
    <color key="text_ghost">#9c9cb0</color>
    <color key="btn_primary_bg">#ffffff</color>
    <color key="btn_primary_text">#000000</color>
    <color key="btn_primary_hover">#e5e5e5</color>
    <color key="btn_secondary_bg">#121217</color>
    <color key="btn_secondary_hover">#1d1d26</color>
    <color key="btn_secondary_text">#ffffff</color>
    <color key="btn_modal_cancel_bg">#121217</color>
    <color key="progress_track">#262633</color>
    <color key="progress_fill">#ffffff</color>
  </dark>
</theme>
"##,
    ),
    (
        "ocean.xml",
        r##"<?xml version="1.0" encoding="UTF-8"?>
<theme name="Ocean">
  <light>
    <color key="bg_window">#f4f9fc</color>
    <color key="bg_titlebar">#eaf3f8</color>
    <color key="bg_sidebar">#e7f1f7</color>
    <color key="bg_surface">#f9fcfe</color>
    <color key="bg_surface_elevated">#ffffff</color>
    <color key="bg_control">#dfedf5</color>
    <color key="bg_control_active">#ffffff</color>
    <color key="bg_nav_active">#d3e6f2</color>
    <color key="bg_icon_badge">#dfedf5</color>
    <color key="bg_icon_badge_active">#0284c7</color>
    <color key="bg_input">#f5fafd</color>
    <color key="border">#cbdfec</color>
    <color key="border_subtle">#bdd5e5</color>
    <color key="border_strong">#0284c7</color>
    <color key="border_input">#648da6</color>
    <color key="border_ghost">#c4d9e8</color>
    <color key="text_primary">#0c2233</color>
    <color key="text_secondary">#48657a</color>
    <color key="text_muted">#527085</color>
    <color key="text_subtle">#3e5a6e</color>
    <color key="text_ghost">#48657a</color>
    <color key="btn_primary_bg">#0284c7</color>
    <color key="btn_primary_text">#ffffff</color>
    <color key="btn_primary_hover">#0369a1</color>
    <color key="btn_secondary_bg">#ffffff</color>
    <color key="btn_secondary_hover">#edf6fb</color>
    <color key="btn_secondary_text">#0c2233</color>
    <color key="btn_modal_cancel_bg">#f4f9fc</color>
    <color key="progress_track">#d3e6f2</color>
    <color key="progress_fill">#0284c7</color>
  </light>
  <dark>
    <color key="bg_window">#09131f</color>
    <color key="bg_titlebar">#0e1b2b</color>
    <color key="bg_sidebar">#0c1725</color>
    <color key="bg_surface">#122236</color>
    <color key="bg_surface_elevated">#182c45</color>
    <color key="bg_control">#1e3552</color>
    <color key="bg_control_active">#28466b</color>
    <color key="bg_nav_active">#223c5c</color>
    <color key="bg_icon_badge">#1e3552</color>
    <color key="bg_icon_badge_active">#38bdf8</color>
    <color key="bg_input">#0d1929</color>
    <color key="border">#243c59</color>
    <color key="border_subtle">#335073</color>
    <color key="border_strong">#38bdf8</color>
    <color key="border_input">#5885ad</color>
    <color key="border_ghost">#2b4563</color>
    <color key="text_primary">#ecf6ff</color>
    <color key="text_secondary">#93b0cc</color>
    <color key="text_muted">#84a3c2</color>
    <color key="text_subtle">#a3bed9</color>
    <color key="text_ghost">#93b0cc</color>
    <color key="btn_primary_bg">#38bdf8</color>
    <color key="btn_primary_text">#082032</color>
    <color key="btn_primary_hover">#7dd3fc</color>
    <color key="btn_secondary_bg">#182c45</color>
    <color key="btn_secondary_hover">#213b5c</color>
    <color key="btn_secondary_text">#ecf6ff</color>
    <color key="btn_modal_cancel_bg">#182c45</color>
    <color key="progress_track">#243c59</color>
    <color key="progress_fill">#38bdf8</color>
  </dark>
</theme>
"##,
    ),
    (
        "catppuccin.xml",
        r##"<?xml version="1.0" encoding="UTF-8"?>
<theme name="Catppuccin">
  <light>
    <color key="bg_window">#eff1f5</color>
    <color key="bg_titlebar">#e6e9ef</color>
    <color key="bg_sidebar">#e6e9ef</color>
    <color key="bg_surface">#f5f7fa</color>
    <color key="bg_surface_elevated">#ffffff</color>
    <color key="bg_control">#dce0e8</color>
    <color key="bg_control_active">#ffffff</color>
    <color key="bg_nav_active">#ccd0da</color>
    <color key="bg_icon_badge">#dce0e8</color>
    <color key="bg_icon_badge_active">#8839ef</color>
    <color key="bg_input">#f5f7fa</color>
    <color key="border">#ccd0da</color>
    <color key="border_subtle">#bcc0cc</color>
    <color key="border_strong">#8839ef</color>
    <color key="border_input">#8c8fa1</color>
    <color key="border_ghost">#bcc0cc</color>
    <color key="text_primary">#4c4f69</color>
    <color key="text_secondary">#6c6f85</color>
    <color key="text_muted">#7c7f93</color>
    <color key="text_subtle">#5c5f77</color>
    <color key="text_ghost">#6c6f85</color>
    <color key="btn_primary_bg">#8839ef</color>
    <color key="btn_primary_text">#ffffff</color>
    <color key="btn_primary_hover">#7427dc</color>
    <color key="btn_secondary_bg">#ffffff</color>
    <color key="btn_secondary_hover">#e6e9ef</color>
    <color key="btn_secondary_text">#4c4f69</color>
    <color key="btn_modal_cancel_bg">#eff1f5</color>
    <color key="progress_track">#ccd0da</color>
    <color key="progress_fill">#8839ef</color>
  </light>
  <dark>
    <color key="bg_window">#11111b</color>
    <color key="bg_titlebar">#181825</color>
    <color key="bg_sidebar">#181825</color>
    <color key="bg_surface">#1e1e2e</color>
    <color key="bg_surface_elevated">#252538</color>
    <color key="bg_control">#313244</color>
    <color key="bg_control_active">#45475a</color>
    <color key="bg_nav_active">#313244</color>
    <color key="bg_icon_badge">#313244</color>
    <color key="bg_icon_badge_active">#cba6f7</color>
    <color key="bg_input">#181825</color>
    <color key="border">#313244</color>
    <color key="border_subtle">#45475a</color>
    <color key="border_strong">#cba6f7</color>
    <color key="border_input">#7f849c</color>
    <color key="border_ghost">#45475a</color>
    <color key="text_primary">#cdd6f4</color>
    <color key="text_secondary">#a6adc8</color>
    <color key="text_muted">#9399b2</color>
    <color key="text_subtle">#bac2de</color>
    <color key="text_ghost">#a6adc8</color>
    <color key="btn_primary_bg">#cba6f7</color>
    <color key="btn_primary_text">#11111b</color>
    <color key="btn_primary_hover">#dcc2fa</color>
    <color key="btn_secondary_bg">#252538</color>
    <color key="btn_secondary_hover">#313244</color>
    <color key="btn_secondary_text">#cdd6f4</color>
    <color key="btn_modal_cancel_bg">#252538</color>
    <color key="progress_track">#313244</color>
    <color key="progress_fill">#cba6f7</color>
  </dark>
</theme>
"##,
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
    for (filename, content) in DEFAULT_THEMES {
        let p = dir.join(filename);
        if !p.exists() {
            let _ = fs::write(p, content);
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

fn extract_section<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let rest = &xml[start..];
    let end = rest.find(&close)?;
    Some(&rest[..end])
}

fn parse_colors(fragment: &str) -> HashMap<String, String> {
    let mut colors = HashMap::new();
    let mut cursor = fragment;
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
    colors
}

/// Maps legacy flat theme keys (window_bg, fg, accent, ...) into --qs-* keys
fn normalize_legacy_keys(raw: HashMap<String, String>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for (k, v) in raw {
        match k.as_str() {
            "window_bg" => {
                out.insert("bg_window".to_string(), v.clone());
                out.insert("bg_sidebar".to_string(), v);
            }
            "view_bg" => {
                out.insert("bg_titlebar".to_string(), v);
            }
            "card_bg" => {
                out.insert("bg_surface".to_string(), v);
            }
            "elevated_bg" => {
                out.insert("bg_surface_elevated".to_string(), v.clone());
                out.insert("btn_secondary_bg".to_string(), v);
            }
            "hover_bg" => {
                out.insert("bg_control".to_string(), v.clone());
                out.insert("bg_icon_badge".to_string(), v);
            }
            "fg" => {
                out.insert("text_primary".to_string(), v.clone());
                out.insert("btn_secondary_text".to_string(), v);
            }
            "fg_muted" => {
                out.insert("text_secondary".to_string(), v.clone());
                out.insert("text_muted".to_string(), v);
            }
            "accent" => {
                out.insert("btn_primary_bg".to_string(), v.clone());
                out.insert("progress_fill".to_string(), v);
            }
            "accent_fg" => {
                out.insert("btn_primary_text".to_string(), v);
            }
            _ => {
                out.insert(k, v);
            }
        }
    }
    out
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

    let light_section = extract_section(xml, "light").map(parse_colors);
    let dark_section = extract_section(xml, "dark").map(parse_colors);

    let (light, dark) = match (light_section, dark_section) {
        (Some(l), Some(d)) if !l.is_empty() && !d.is_empty() => (l, d),
        (Some(l), Some(_)) if !l.is_empty() => (l.clone(), l),
        (Some(_), Some(d)) if !d.is_empty() => (d.clone(), d),
        (Some(l), None) if !l.is_empty() => (l.clone(), l),
        (None, Some(d)) if !d.is_empty() => (d.clone(), d),
        _ => {
            // Backward compatibility for legacy flat XML theme files
            let flat = normalize_legacy_keys(parse_colors(xml));
            if flat.is_empty() {
                return None;
            }
            (flat.clone(), flat)
        }
    };

    Some(ThemeDef {
        id,
        name,
        light,
        dark,
    })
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
        if a.id == "default" {
            std::cmp::Ordering::Less
        } else if b.id == "default" {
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
