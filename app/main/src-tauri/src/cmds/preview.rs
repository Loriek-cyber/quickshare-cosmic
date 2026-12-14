use std::fs;
use std::path::Path;
use std::process::Command;

const BASE64_TABLE: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i < input.len() {
        let b0 = input[i] as u32;
        let b1 = if i + 1 < input.len() {
            input[i + 1] as u32
        } else {
            0
        };
        let b2 = if i + 2 < input.len() {
            input[i + 2] as u32
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(BASE64_TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(BASE64_TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if i + 1 < input.len() {
            out.push(BASE64_TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < input.len() {
            out.push(BASE64_TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

fn preview_image(path: &Path, ext: &str) -> Option<String> {
    if ext == "svg" {
        let meta = fs::metadata(path).ok()?;
        if meta.len() > 512 * 1024 {
            return None;
        }
        let bytes = fs::read(path).ok()?;
        return Some(format!(
            "data:image/svg+xml;base64,{}",
            base64_encode(&bytes)
        ));
    }

    // Prefer ImageMagick thumbnail so even large photos render fast and auto-oriented
    let arg = format!("{}[0]", path.to_string_lossy());
    if let Ok(output) = Command::new("magick")
        .args([&arg, "-auto-orient", "-thumbnail", "320x320>", "-quality", "82", "jpeg:-"])
        .output()
    {
        if output.status.success() && !output.stdout.is_empty() {
            return Some(format!(
                "data:image/jpeg;base64,{}",
                base64_encode(&output.stdout)
            ));
        }
    }

    // Fallback: direct read for reasonably sized images
    let meta = fs::metadata(path).ok()?;
    if meta.len() > 5 * 1024 * 1024 {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    let mime = match ext {
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        _ => "image/jpeg",
    };
    Some(format!("data:{mime};base64,{}", base64_encode(&bytes)))
}

fn preview_pdf(path: &Path) -> Option<String> {
    let output = Command::new("pdftoppm")
        .args(["-png", "-f", "1", "-l", "1", "-scale-to", "320"])
        .arg(path)
        .output()
        .ok()?;
    if output.status.success() && !output.stdout.is_empty() {
        return Some(format!(
            "data:image/png;base64,{}",
            base64_encode(&output.stdout)
        ));
    }
    None
}

fn preview_video(path: &Path) -> Option<String> {
    for seek in ["00:00:01", "00:00:00"] {
        if let Ok(output) = Command::new("ffmpeg")
            .args(["-v", "error", "-ss", seek, "-i"])
            .arg(path)
            .args([
                "-frames:v",
                "1",
                "-vf",
                "scale=320:-1",
                "-f",
                "image2pipe",
                "-vcodec",
                "mjpeg",
                "-",
            ])
            .output()
        {
            if output.status.success() && !output.stdout.is_empty() {
                return Some(format!(
                    "data:image/jpeg;base64,{}",
                    base64_encode(&output.stdout)
                ));
            }
        }
    }
    None
}

fn preview_office(path: &Path) -> Option<String> {
    let candidates = [
        ("Thumbnails/thumbnail.png", "image/png"),
        ("docProps/thumbnail.jpeg", "image/jpeg"),
        ("docProps/thumbnail.png", "image/png"),
    ];
    for (entry, mime) in candidates {
        if let Ok(output) = Command::new("unzip")
            .arg("-p")
            .arg(path)
            .arg(entry)
            .output()
        {
            if output.status.success() && output.stdout.len() > 64 {
                return Some(format!(
                    "data:{mime};base64,{}",
                    base64_encode(&output.stdout)
                ));
            }
        }
    }
    None
}

fn preview_text(path: &Path) -> Option<String> {
    let raw = fs::read(path).ok()?;
    let slice = &raw[..raw.len().min(4096)];
    let text = String::from_utf8_lossy(slice);
    let mut lines_svg = String::new();
    let mut y = 26;
    for line in text.lines().take(13) {
        let trimmed: String = line.chars().take(26).collect();
        let escaped = xml_escape(&trimmed);
        lines_svg.push_str(&format!(
            r##"<text x="12" y="{y}" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="8.5" fill="#333333">{escaped}</text>"##
        ));
        y += 13;
    }
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="160" height="205" viewBox="0 0 160 205"><rect width="160" height="205" rx="8" fill="#ffffff"/><rect x="0.5" y="0.5" width="159" height="204" rx="7.5" fill="none" stroke="#e2e2e2"/>{lines_svg}</svg>"##
    );
    Some(format!(
        "data:image/svg+xml;base64,{}",
        base64_encode(svg.as_bytes())
    ))
}

fn build_preview(path_str: &str) -> Option<String> {
    let path = Path::new(path_str);
    if !path.is_file() {
        return None;
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" | "avif" | "heic" | "tif" | "tiff"
        | "svg" => preview_image(path, &ext),
        "pdf" => preview_pdf(path),
        "mp4" | "mov" | "mkv" | "webm" | "avi" | "m4v" => preview_video(path),
        "docx" | "pptx" | "xlsx" | "odt" | "odp" | "ods" => preview_office(path),
        "txt" | "md" | "json" | "xml" | "csv" | "html" | "css" | "js" | "ts" | "rs" | "py"
        | "c" | "cpp" | "h" | "sh" | "yaml" | "yml" | "toml" | "log" | "ini" | "conf" => {
            preview_text(path)
        }
        _ => None,
    }
}

#[tauri::command]
pub async fn get_file_preview(path: String) -> Result<Option<String>, String> {
    tokio::task::spawn_blocking(move || build_preview(&path))
        .await
        .map_err(|e| e.to_string())
}
