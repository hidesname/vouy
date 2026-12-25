use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folio {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub content: String,
    pub updated_ms: u64,
    pub version: u32,
}

fn dir(scope: &str) -> PathBuf {
    let safe: String = scope.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let name = if safe.is_empty() { "default".to_string() } else { safe };
    crate::config::dir().join("folios").join(name)
}

fn slug(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_matches('-');
    let base = if out.is_empty() { "folio" } else { out };
    if out.len() <= 48 && !title.chars().any(|c| c.is_alphanumeric() && !c.is_ascii()) {
        return base.into();
    }
    let hash = title.trim().bytes().fold(0x811c_9dc5_u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193));
    format!("{}-{hash:08x}", base[..base.len().min(39)].trim_end_matches('-'))
}

fn old_slug(title: &str) -> String {
    let ascii: String = title.chars().map(|c| if c.is_ascii() { c } else { ' ' }).collect();
    let words: Vec<String> = ascii.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_ascii_lowercase).collect();
    let out: String = words.join("-").chars().take(48).collect();
    if out.is_empty() { "folio".into() } else { out }
}

fn saved_id(root: &Path, id: &str) -> String {
    let plain = !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if plain && root.join(format!("{id}.json")).is_file() { id.into() } else { slug(id) }
}

fn id_for_title(root: &Path, title: &str) -> String {
    let old = old_slug(title);
    let same = std::fs::read_to_string(root.join(format!("{old}.json")))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|v| v["title"].as_str() == Some(title.trim()));
    if same { old } else { slug(title) }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn from_value(v: Value) -> Option<Folio> {
    Some(Folio {
        id: v["id"].as_str()?.to_string(),
        title: v["title"].as_str().unwrap_or("Untitled").to_string(),
        kind: v["kind"].as_str().unwrap_or("markdown").to_string(),
        content: v["content"].as_str().unwrap_or("").to_string(),
        updated_ms: v["updated_ms"].as_u64().unwrap_or(0),
        version: v["version"].as_u64().unwrap_or(1) as u32,
    })
}

pub fn ext_for_kind(kind: &str) -> &'static str {
    match kind.to_ascii_lowercase().as_str() {
        "html" | "presentation" => "html",
        "mdx" => "mdx",
        "table" | "spreadsheet" => "csv",
        "xlsx" => "xlsx",
        "docx" => "docx",
        "pptx" => "pptx",
        "pdf" => "pdf",
        "document" => "md",
        "chart" => "json",
        "diagram" => "mmd",
        "diff" => "diff",
        "3d" => "obj",
        "terminal" => "log",
        "code" => "txt",
        _ => "md",
    }
}

pub fn kind_badge(kind: &str) -> &'static str {
    match kind.to_ascii_lowercase().as_str() {
        "mdx" => "MDX",
        "html" => "HTML",
        "chart" => "Chart",
        "table" => "Table",
        "spreadsheet" | "xlsx" => "Sheet",
        "docx" | "document" => "Word",
        "pptx" | "presentation" => "Slides",
        "pdf" => "PDF",
        "diagram" => "Diagram",
        "diff" => "Diff",
        "3d" => "3D",
        "media" => "Media",
        "terminal" => "Terminal",
        "code" => "Code",
        _ => "Doc",
    }
}

#[allow(dead_code)]
pub fn is_office_kind(kind: &str) -> bool {
    matches!(
        kind.to_ascii_lowercase().as_str(),
        "document" | "docx" | "xlsx" | "pptx" | "pdf" | "spreadsheet" | "table"
    )
}

pub fn load_all(scope: &str) -> Vec<Folio> {
    let root = dir(scope);
    let Ok(rd) = std::fs::read_dir(root) else { return vec![] };
    let mut list: Vec<Folio> = rd
        .flatten()
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("json"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| serde_json::from_str::<Value>(&t).ok())
        .filter_map(from_value)
        .collect();
    list.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms));
    list
}

pub fn upsert(scope: &str, id: Option<&str>, title: &str, kind: &str, content: &str) -> Result<Folio, String> {
    let root = dir(scope);
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let fid = id.map(str::trim).filter(|s| !s.is_empty()).map(|s| saved_id(&root, s)).unwrap_or_else(|| id_for_title(&root, title));
    let file_path = root.join(format!("{fid}.json"));
    let prev_version = std::fs::read_to_string(&file_path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["version"].as_u64())
        .unwrap_or(0) as u32;
    let folio = Folio {
        id: fid.clone(),
        title: if title.trim().is_empty() { fid.clone() } else { title.trim().to_string() },
        kind: if kind.trim().is_empty() { "markdown".into() } else { kind.trim().to_ascii_lowercase() },
        content: content.to_string(),
        updated_ms: now_ms(),
        version: prev_version.saturating_add(1),
    };
    let val = json!({
        "id": folio.id,
        "title": folio.title,
        "kind": folio.kind,
        "content": folio.content,
        "updated_ms": folio.updated_ms,
        "version": folio.version,
    });
    let text = serde_json::to_string_pretty(&val).map_err(|e| e.to_string())?;
    std::fs::write(&file_path, text).map_err(|e| e.to_string())?;
    Ok(folio)
}

pub fn remove(scope: &str, id: &str) {
    let root = dir(scope);
    let _ = std::fs::remove_file(root.join(format!("{}.json", saved_id(&root, id))));
}

pub fn export_safe(folio: &Folio, cwd: &str) -> Result<PathBuf, String> {
    let base = if cwd.trim().is_empty() {
        crate::config::dir().join("exports")
    } else {
        Path::new(cwd).join(".vouy-folios")
    };
    std::fs::create_dir_all(&base).map_err(|e| e.to_string())?;
    let dest = base.join(format!("{}.{}", folio.id, ext_for_kind(&folio.kind)));
    std::fs::write(&dest, &folio.content).map_err(|e| e.to_string())?;
    Ok(dest)
}

pub fn write_sandbox_html(folio: &Folio) -> Result<PathBuf, String> {
    let dir = crate::config::dir().join("cache/folio-preview");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{}.html", folio.id));
    let csp = "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'self' data: blob: 'unsafe-inline'; connect-src 'none';\">";
    let lower = folio.content.to_ascii_lowercase();
    let html = if lower.contains("<html") {
        if let Some(pos) = lower.find("<head")
            && let Some(end_rel) = folio.content[pos..].find('>')
        {
            let insert_at = pos + end_rel + 1;
            format!("{}{csp}{}", &folio.content[..insert_at], &folio.content[insert_at..])
        } else {
            format!("{csp}\n{}", folio.content)
        }
    } else {
        let safe_title = folio.title.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        format!(
            "<!doctype html><html><head><meta charset=\"utf-8\">{csp}<title>{}</title>\
             <style>body{{margin:24px;font-family:system-ui,-apple-system,sans-serif;background:#111216;color:#f4f4f5}}</style>\
             </head><body>{}</body></html>",
            safe_title, folio.content
        )
    };
    std::fs::write(&path, html).map_err(|e| e.to_string())?;
    Ok(path)
}

pub fn parse_table(content: &str) -> (Vec<String>, Vec<Vec<String>>) {
    let trimmed = content.trim();
    if trimmed.starts_with('[')
        && let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(trimmed)
    {
        let mut headers: Vec<String> = Vec::new();
        for item in &arr {
            if let Some(obj) = item.as_object() {
                for k in obj.keys() {
                    if !headers.contains(k) {
                        headers.push(k.clone());
                    }
                }
            }
        }
        let rows: Vec<Vec<String>> = arr
            .iter()
            .filter_map(|item| item.as_object())
            .map(|obj| {
                headers
                    .iter()
                    .map(|h| match obj.get(h) {
                        Some(Value::String(s)) => s.clone(),
                        Some(Value::Null) | None => String::new(),
                        Some(other) => other.to_string(),
                    })
                    .collect()
            })
            .collect();
        return (headers, rows);
    }

    let delim = if trimmed.lines().next().is_some_and(|l| l.contains('\t')) { '\t' } else { ',' };
    let parsed = parse_rfc4180_rows(trimmed, delim);
    let mut iter = parsed.into_iter();
    let Some(headers) = iter.next() else { return (vec![], vec![]) };
    let rows = iter.collect();
    (headers, rows)
}

fn parse_rfc4180_rows(input: &str, delim: char) -> Vec<Vec<String>> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
        } else if c == '"' && field.is_empty() {
            in_quotes = true;
        } else if c == delim {
            row.push(field.trim().to_string());
            field.clear();
        } else if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            row.push(field.trim().to_string());
            field.clear();
            if row.iter().any(|s| !s.is_empty()) {
                rows.push(std::mem::take(&mut row));
            } else {
                row.clear();
            }
        } else if c == '\n' {
            row.push(field.trim().to_string());
            field.clear();
            if row.iter().any(|s| !s.is_empty()) {
                rows.push(std::mem::take(&mut row));
            } else {
                row.clear();
            }
        } else {
            field.push(c);
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field.trim().to_string());
        if row.iter().any(|s| !s.is_empty()) {
            rows.push(row);
        }
    }
    rows
}

pub fn parse_chart_series(content: &str) -> Vec<(String, f64)> {
    let trimmed = content.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        let arr = v.as_array().or_else(|| v["data"].as_array());
        if let Some(items) = arr {
            return items
                .iter()
                .filter_map(|it| {
                    let label = it["label"].as_str().or_else(|| it["name"].as_str())?.to_string();
                    let val = it["value"].as_f64().or_else(|| it["y"].as_f64())?;
                    Some((label, val))
                })
                .collect();
        }
    }
    trimmed
        .lines()
        .filter_map(|line| {
            let (l, r) = line.split_once(',')?;
            let val = r.trim().parse::<f64>().ok()?;
            Some((l.trim().trim_matches('"').to_string(), val))
        })
        .collect()
}

pub fn parse_slides(content: &str) -> Vec<String> {
    let slides: Vec<String> = content
        .split("\n---")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if slides.is_empty() {
        vec![content.trim().to_string()]
    } else {
        slides
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_versions_and_roundtrips() {
        assert_eq!(slug("API Design Spec!"), "api-design-spec");
        assert_eq!(slug("   "), "folio");
        let scope = format!("test-{}", now_ms());
        let f1 = upsert(&scope, None, "Architecture", "markdown", "# Hello\nWorld").unwrap();
        assert_eq!(f1.id, "architecture");
        assert_eq!(f1.version, 1);
        let f2 = upsert(&scope, Some(&f1.id), "Architecture", "markdown", "# Hello v2").unwrap();
        assert_eq!(f2.version, 2);
        let list = load_all(&scope);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].content, "# Hello v2");
        remove(&scope, &f1.id);
        assert!(load_all(&scope).is_empty());
        let _ = std::fs::remove_dir_all(dir(&scope));
    }

    #[test]
    fn titles_in_any_script_keep_their_own_file() {
        let scope = format!("test-script-{}", now_ms());
        let put = |id: Option<&str>, title: &str| upsert(&scope, id, title, "markdown", title).unwrap();
        let plan = put(None, "Q3 计划");
        let budget = put(None, "Q3 预算");
        put(None, "Привет");
        put(None, "مرحبا");
        assert_eq!(load_all(&scope).len(), 4);
        assert_ne!(plan.id, budget.id);
        assert_eq!(put(Some(&plan.id), "Q3 计划").version, 2);
        assert_eq!(put(None, "Q3 计划").version, 3);
        remove(&scope, &plan.id);
        assert_eq!(load_all(&scope).len(), 3);
        let _ = std::fs::remove_dir_all(dir(&scope));
    }

    #[test]
    fn folios_saved_under_an_older_id_can_be_updated_and_removed() {
        let scope = format!("test-old-{}", now_ms());
        let root = dir(&scope);
        std::fs::create_dir_all(&root).unwrap();
        let cut = format!("{}-", "a".repeat(47));
        for (id, title) in [("folio", "计划"), (cut.as_str(), "Long")] {
            std::fs::write(root.join(format!("{id}.json")), json!({"id": id, "title": title, "version": 1}).to_string()).unwrap();
        }
        assert_eq!(upsert(&scope, None, "计划", "markdown", "new").unwrap().id, "folio");
        assert_eq!(upsert(&scope, Some(&cut), "Long", "markdown", "new").unwrap().version, 2);
        remove(&scope, &cut);
        remove(&scope, "folio");
        assert!(load_all(&scope).is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn parses_tables_charts_and_slides() {
        let (h, r) = parse_table("Model,Tokens,Note\nBefore,6500,\"High, \"\"raw\"\"\"\nAfter,120,Clean");
        assert_eq!(h, vec!["Model", "Tokens", "Note"]);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0], vec!["Before", "6500", "High, \"raw\""]);

        let series = parse_chart_series(r#"[{"label":"Before","value":6500},{"label":"After","value":120}]"#);
        assert_eq!(series.len(), 2);
        assert_eq!(series[0].0, "Before");

        let slides = parse_slides("# Slide 1\nBody\n---\n# Slide 2\nDone");
        assert_eq!(slides.len(), 2);
    }
}
