use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn percent_encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len() + 16);
    for b in path.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(b as char);
            }
            _ => {
                out.push_str(&format!("%{:02X}", b));
            }
        }
    }
    out
}

fn resolve_file_paths(destination: &str, files: &[String]) -> Vec<PathBuf> {
    let dest_path = Path::new(destination);
    if dest_path.is_file() {
        return vec![dest_path.to_path_buf()];
    }

    let mut resolved = Vec::new();
    for f in files {
        let candidate = Path::new(f);
        if candidate.is_file() {
            resolved.push(candidate.to_path_buf());
        } else {
            let joined = dest_path.join(f);
            if joined.is_file() {
                resolved.push(joined);
            }
        }
    }
    resolved
}

#[tauri::command]
pub fn copy_received_files(
    destination: String,
    files: Vec<String>,
    max_mb: u64,
) -> Result<bool, String> {
    if max_mb == 0 {
        return Ok(false);
    }

    let paths = resolve_file_paths(&destination, &files);
    if paths.is_empty() {
        return Ok(false);
    }

    let max_bytes = max_mb.saturating_mul(1024 * 1024);
    let mut total_bytes: u64 = 0;
    for p in &paths {
        if let Ok(meta) = fs::metadata(p) {
            total_bytes = total_bytes.saturating_add(meta.len());
        }
    }

    if total_bytes == 0 || total_bytes > max_bytes {
        return Ok(false);
    }

    let mut uri_list = String::new();
    for p in &paths {
        if let Some(s) = p.to_str() {
            uri_list.push_str("file://");
            uri_list.push_str(&percent_encode_path(s));
            uri_list.push_str("\r\n");
        }
    }

    let mut child = Command::new("/usr/bin/wl-copy")
        .args(["--type", "text/uri-list"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to spawn wl-copy: {}", e))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(uri_list.as_bytes())
            .map_err(|e| format!("Failed to write to wl-copy: {}", e))?;
    }

    let _ = child.wait();
    Ok(true)
}

fn percent_decode_uri(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[tauri::command]
pub fn read_clipboard_for_send() -> Result<Vec<String>, String> {
    let list_out = Command::new("/usr/bin/wl-paste")
        .arg("--list-types")
        .output()
        .map_err(|e| format!("wl-paste failed: {e}"))?;

    if !list_out.status.success() {
        return Ok(Vec::new());
    }

    let types: Vec<String> = String::from_utf8_lossy(&list_out.stdout)
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();

    // 1. Copied files from file manager (text/uri-list)
    if types.iter().any(|t| t == "text/uri-list") {
        let out = Command::new("/usr/bin/wl-paste")
            .args(["--no-newline", "--type", "text/uri-list"])
            .output()
            .map_err(|e| format!("wl-paste uri-list failed: {e}"))?;
        if out.status.success() {
            let mut files = Vec::new();
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let trimmed = line.trim();
                if let Some(raw_path) = trimmed.strip_prefix("file://") {
                    let decoded = percent_decode_uri(raw_path);
                    if Path::new(&decoded).is_file() {
                        files.push(decoded);
                    }
                }
            }
            if !files.is_empty() {
                return Ok(files);
            }
        }
    }

    // 2. Copied image (screenshots, browser images, etc.)
    for (mime, ext) in [
        ("image/png", "png"),
        ("image/jpeg", "jpg"),
        ("image/webp", "webp"),
    ] {
        if types.iter().any(|t| t == mime) {
            let out = Command::new("/usr/bin/wl-paste")
                .args(["--type", mime])
                .output()
                .map_err(|e| format!("wl-paste image failed: {e}"))?;
            if out.status.success() && !out.stdout.is_empty() {
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                let path = format!("/tmp/clipboard-image-{ts}.{ext}");
                fs::write(&path, &out.stdout)
                    .map_err(|e| format!("Failed to save clipboard image: {e}"))?;
                return Ok(vec![path]);
            }
        }
    }

    // 3. Copied plain text / file path
    if types
        .iter()
        .any(|t| t.starts_with("text/plain") || t == "UTF8_STRING")
    {
        let out = Command::new("/usr/bin/wl-paste")
            .arg("--no-newline")
            .output()
            .map_err(|e| format!("wl-paste text failed: {e}"))?;
        if out.status.success() && !out.stdout.is_empty() {
            let text = String::from_utf8_lossy(&out.stdout);
            let trimmed = text.trim();
            // If user copied a raw file path string
            if !trimmed.contains('\n') && Path::new(trimmed).is_file() {
                return Ok(vec![trimmed.to_string()]);
            }
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let path = format!("/tmp/clipboard-text-{ts}.txt");
            fs::write(&path, &out.stdout)
                .map_err(|e| format!("Failed to save clipboard text: {e}"))?;
            return Ok(vec![path]);
        }
    }

    Ok(Vec::new())
}
