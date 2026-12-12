// [INPUT]: 已停止的托管浏览器、显式 UUID 和原生保存对话框选择。
// [OUTPUT]: HTML 书签、CSV 历史与下载记录、JSON 设置和扩展清单的标准 tar.gz。
// [POS]: 仅显式读取白名单资料；不读 Cookie、登录库、网站存储或 Claude 身份。
// [PROTOCOL]: 变更时更新此头部，然后检查 CLAUDE.md
use super::*;
use flate2::{write::GzEncoder, Compression};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use std::io::Write;
use tauri_plugin_dialog::DialogExt;

const READ_ERROR: &str = "无法读取浏览器导出资料；未生成文件。";
const SAVE_ERROR: &str = "无法保存浏览器导出；请在本机选择新文件名。";
const LIMIT: usize = 64 * 1024 * 1024;
const VISITS: &str = "SELECT u.url, coalesce(u.title, ''), coalesce(strftime('%Y-%m-%dT%H:%M:%SZ', v.visit_time / 1000000 - 11644473600, 'unixepoch'), '') FROM visits v JOIN urls u ON u.id=v.url ORDER BY v.visit_time, v.id";
const DOWNLOADS: &str = "SELECT c.url, coalesce(strftime('%Y-%m-%dT%H:%M:%SZ', d.start_time / 1000000 - 11644473600, 'unixepoch'), ''), CAST(d.received_bytes AS TEXT), CAST(d.total_bytes AS TEXT), CAST(d.state AS TEXT) FROM downloads d JOIN downloads_url_chains c ON c.id=d.id AND c.chain_index=0 ORDER BY d.start_time, d.id";
type Members = Vec<(&'static str, Vec<u8>)>;
const FILES: [&str; 6] = ["bookmarks.html", "history.csv", "downloads.csv", "environment.json", "preferences.json", "extensions.json"];

fn validate_selection(selected: &[String]) -> Result<(), String> {
    if selected.is_empty() || selected.len() > FILES.len() || selected.iter().enumerate().any(|(i, f)| !FILES.contains(&f.as_str()) || selected[..i].contains(f)) {
        return Err("请选择有效的导出文件。".into());
    }
    Ok(())
}

fn web_url(value: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(value).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() || !url.username().is_empty() || url.password().is_some() { return None; }
    url.set_query(None);
    url.set_fragment(None);
    Some(url.into())
}

fn html(value: &str) -> String {
    value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn bookmark_node(value: &Value, out: &mut String) -> Result<(), String> {
    let title = html(value["name"].as_str().ok_or(READ_ERROR)?);
    match value["type"].as_str() {
        Some("folder") => {
            out.push_str(&format!("<DT><H3>{title}</H3>\n<DL><p>\n"));
            for child in value["children"].as_array().ok_or(READ_ERROR)? { bookmark_node(child, out)?; }
            out.push_str("</DL><p>\n");
        }
        Some("url") => if let Some(url) = web_url(value["url"].as_str().ok_or(READ_ERROR)?) {
            let added = value["date_added"].as_str().and_then(|v| v.parse::<u64>().ok())
                .and_then(|v| v.checked_sub(11_644_473_600_000_000)).map(|v| format!(" ADD_DATE=\"{}\"", v / 1_000_000)).unwrap_or_default();
            out.push_str(&format!("<DT><A HREF=\"{}\"{added}>{title}</A>\n", html(&url)));
        },
        _ => return Err(READ_ERROR.into()),
    }
    if out.len() > LIMIT { return Err(READ_ERROR.into()); }
    Ok(())
}

fn bookmarks(value: &Value) -> Result<Vec<u8>, String> {
    if value["version"] != 1 { return Err(READ_ERROR.into()); }
    let mut out = String::from("<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\n<TITLE>Bookmarks</TITLE>\n<H1>Bookmarks</H1>\n<DL><p>\n");
    for node in value["roots"].as_object().ok_or(READ_ERROR)?.values() {
        if matches!(node["type"].as_str(), Some("folder" | "url")) { bookmark_node(node, &mut out)?; }
    }
    out.push_str("</DL><p>\n");
    Ok(out.into_bytes())
}

fn checked_file(root: &Path, path: &Path) -> Result<Option<fs::Metadata>, String> {
    profile::check_path(root, path)?;
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => { private::safe(path)?; Ok(Some(meta)) }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        _ => Err(READ_ERROR.into()),
    }
}

fn csv_cell(out: &mut Vec<u8>, value: &str) {
    out.push(b'"');
    if value.starts_with(['\t', '\r', '\n']) || value.trim_start().starts_with(['=', '+', '-', '@', '＝', '＋', '－', '＠']) { out.push(b'\''); }
    for &byte in value.as_bytes() {
        if byte == b'"' { out.push(b'"'); }
        out.push(byte);
    }
    out.push(b'"');
}

fn csv(db: &Connection, header: &[u8], query: &str) -> Result<Vec<u8>, rusqlite::Error> {
    let mut out = header.to_vec();
    let mut stmt = db.prepare(query)?;
    let n = stmt.column_count();
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let raw: String = row.get(0)?;
        let Some(url) = web_url(&raw) else { continue; };
        csv_cell(&mut out, &url);
        for i in 1..n {
            out.push(b',');
            csv_cell(&mut out, &row.get::<_, String>(i)?);
        }
        out.extend_from_slice(b"\r\n");
        if out.len() > LIMIT { return Err(rusqlite::Error::InvalidQuery); }
    }
    Ok(out)
}

fn history(root: &Path, profile: &Path, members: &mut Members, skipped: &mut Vec<&'static str>, wanted: impl Fn(&str) -> bool) -> Result<(), String> {
    if !wanted("history.csv") && !wanted("downloads.csv") { return Ok(()); }
    let file = profile.join("History");
    let Some(meta) = checked_file(root, &file)? else { return Ok(()); };
    let clean = || -> Result<bool, String> {
        for suffix in ["History-wal", "History-journal"] {
            if checked_file(root, &profile.join(suffix))?.is_some_and(|m| m.len() > 0) { return Ok(false); }
        }
        Ok(true)
    };
    if !clean()? || meta.len() > (LIMIT as u64) * 4 {
        skipped.extend(["history.csv", "downloads.csv"].into_iter().filter(|name| wanted(name)));
        return Ok(());
    }
    let mut uri = reqwest::Url::from_file_path(&file).map_err(|_| READ_ERROR)?;
    uri.query_pairs_mut().append_pair("immutable", "1");
    let db = Connection::open_with_flags(uri.as_str(), OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NOFOLLOW).map_err(|_| READ_ERROR)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;").map_err(|_| READ_ERROR)?;
    let mut results = Vec::new();
    for (name, header, query) in [
        ("history.csv", &b"url,title,visited_at_utc\r\n"[..], VISITS),
        ("downloads.csv", &b"url,started_at_utc,received_bytes,total_bytes,state\r\n"[..], DOWNLOADS),
    ] {
        if !wanted(name) { continue; }
        match csv(&db, header, query) {
            Ok(data) => results.push((name, data)),
            Err(_) => skipped.push(name),
        }
    }
    if !clean()? { return Err(READ_ERROR.into()); }
    members.extend(results);
    Ok(())
}

fn extensions(root: &Path, path: &Path) -> Result<Vec<Value>, String> {
    profile::check_path(root, path)?;
    if !path.exists() { return Ok(vec![]); }
    private::safe(path)?;
    let mut out = Vec::new();
    for entry in fs::read_dir(path).map_err(|_| READ_ERROR)? {
        let entry = entry.map_err(|_| READ_ERROR)?;
        let id = entry.file_name();
        let Some(id) = id.to_str().filter(|id| id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b))) else { continue; };
        if !entry.file_type().map_err(|_| READ_ERROR)?.is_dir() { continue; }
        let dir = entry.path();
        private::safe(&dir)?;
        let mut versions = Vec::new();
        for version in fs::read_dir(dir).map_err(|_| READ_ERROR)? {
            let version = version.map_err(|_| READ_ERROR)?;
            if let Some(name) = version.file_name().to_str().filter(|s| s.len() <= 64 && s.starts_with(|c:char| c.is_ascii_digit()) && s.bytes().all(|b| b.is_ascii_digit() || b == b'.' || b == b'_')) {
                if version.file_type().map_err(|_| READ_ERROR)?.is_dir() { versions.push(name.to_owned()); }
            }
        }
        versions.sort();
        out.push(json!({"id":id,"installed_directories":versions}));
    }
    out.sort_by(|a,b| a["id"].as_str().cmp(&b["id"].as_str()));
    Ok(out)
}

fn preferences(value: &Value) -> Value {
    json!({
        "homepage": value["homepage"].as_str().and_then(web_url),
        "homepage_is_newtabpage": value["homepage_is_newtabpage"].as_bool(),
        "show_bookmarks_bar": value["bookmark_bar"]["show_on_all_tabs"].as_bool(),
        "restore_on_startup": value["session"]["restore_on_startup"].as_i64(),
        "startup_urls": value["session"]["startup_urls"].as_array().into_iter().flatten().filter_map(|v| v.as_str().and_then(web_url)).collect::<Vec<_>>(),
        "accept_languages": value["intl"]["accept_languages"].as_str().filter(|s| s.len() <= 256 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b",_- ".contains(&b))),
    })
}

fn json_bytes(value: &Value) -> Result<Vec<u8>, String> {
    serde_json::to_vec_pretty(value).map_err(|_| READ_ERROR.into())
}

fn available(root: &Path) -> Result<Vec<&'static str>, String> {
    let profile = root.join("Default");
    profile::check_path(root, &profile)?;
    let mut files = vec!["environment.json"];
    if profile.is_dir() {
        private::safe(&profile)?;
        for (source, target) in [("Bookmarks", "bookmarks.html"), ("Preferences", "preferences.json")] {
            if checked_file(root, &profile.join(source))?.is_some() { files.push(target); }
        }
        if checked_file(root, &profile.join("History"))?.is_some() { files.extend(["history.csv", "downloads.csv"]); }
        files.push("extensions.json");
    }
    Ok(files)
}

fn collect(root: &Path, item: &Environment, selected: &[&str]) -> Result<(Members, Vec<&'static str>), String> {
    let profile = root.join("Default");
    profile::check_path(root, &profile)?;
    let wanted = |file: &str| selected.contains(&file);
    let mut members = Vec::new();
    let mut skipped = Vec::new();
    if profile.exists() {
        private::safe(&profile)?;
        if wanted("bookmarks.html") {
            if let Some(data) = defaults::read(root, &profile.join("Bookmarks"))? { members.push(("bookmarks.html", bookmarks(&data)?)); }
        }
        if wanted("preferences.json") {
            if let Some(data) = defaults::read(root, &profile.join("Preferences"))? { members.push(("preferences.json", json_bytes(&preferences(&data))?)); }
        }
        history(root, &profile, &mut members, &mut skipped, wanted)?;
        if wanted("extensions.json") { members.push(("extensions.json", json_bytes(&json!(extensions(root, &profile.join("Extensions"))?))?)); }
    }
    for name in FILES {
        if name != "environment.json" && wanted(name) && !members.iter().any(|(file, _)| *file == name) && !skipped.contains(&name) { skipped.push(name); }
    }
    if !wanted("environment.json") { return Ok((members, skipped)); }
    let fingerprint = (!item.browser.native()).then(|| json!({
        "seed":item.config.seed, "follow_machine":item.config.follow_machine,
        "language":item.config.language,"timezone":item.config.timezone,
        "native_graphics":item.config.native_graphics, "seeded_media":item.config.seeded_media,
    }));
    let proxy = config::proxy(&item.config.proxy).ok().flatten().map(|url| url.to_string());
    let filenames: Vec<_> = members.iter().map(|(name, _)| *name).collect();
    members.push(("environment.json", json_bytes(&json!({
        "format":1, "name":item.name, "browser":item.browser, "temporary":item.temporary,
        "fingerprint":fingerprint, "browser_proxy":proxy,
        "files":filenames, "unavailable_files":skipped, "url_policy":"http_and_https_without_query_or_fragment",
        "excluded":["cookies", "passwords", "login_sessions", "open_tabs", "site_storage", "extension_data", "downloaded_files", "claude_identity"],
    }))?));
    Ok((members, skipped))
}

fn save_archive(path: &Path, members: &Members) -> Result<(), String> {
    save_file(path, |file| {
        let mut archive = tar::Builder::new(GzEncoder::new(file, Compression::default()));
        for (name, data) in members {
            let mut header = tar::Header::new_ustar();
            header.set_size(data.len() as u64);
            header.set_mode(0o600);
            archive.append_data(&mut header, name, data.as_slice())?;
        }
        archive.into_inner()?.finish()
    })
}

fn save_exports(path: &Path, members: &Members, requested_count: usize) -> Result<(), String> {
    if requested_count == 1 {
        let (_, data) = members.first().ok_or(READ_ERROR)?;
        save_file(path, |mut file| { file.write_all(data)?; Ok(file) })
    } else { save_archive(path, members) }
}

fn save_file(path: &Path, write: impl FnOnce(fs::File) -> std::io::Result<fs::File>) -> Result<(), String> {
    let parent = path.parent().ok_or(SAVE_ERROR)?;
    private::parents(parent).map_err(|_| SAVE_ERROR)?;
    private::safe(parent).map_err(|_| SAVE_ERROR)?;
    let stage = parent.join(format!(".ccbaga-export-{}", server::nonce()?));
    let file = private::create(&stage).map_err(|_| SAVE_ERROR)?;
    let result = write(file).and_then(|mut file| {
        file.flush()?;
        file.sync_all()?;
        drop(file);
        fs::hard_link(&stage, path)
    });
    let _ = fs::remove_file(stage);
    if result.is_err() { return Err(SAVE_ERROR.into()); }
    private::sync_parent(path);
    Ok(())
}

#[derive(Serialize)]
pub(crate) struct ExportReceipt { file: String, skipped: usize }

fn export_source(app: &tauri::AppHandle, id: &str) -> Result<(PathBuf, PathBuf, Environment), String> {
    let root = environments_root(app)?;
    let item = load(&root, id)?;
    if item.external_profile.is_some() || item.preview.is_some() || item.cleanup_pending {
        return Err("只能导出已停止且未清理的托管浏览器。".into());
    }
    let source = environment_profile(&root, &item)?;
    ensure_stopped(app, id, &source)?;
    Ok((root, source, item))
}

#[tauri::command]
pub(crate) async fn browser_environment_export_files(app: tauri::AppHandle, id: String) -> Result<Vec<&'static str>, String> {
    run(move || {
        let state = app.state::<Browser>();
        let _guard = state.gate.lock().unwrap();
        let (_, source, _) = export_source(&app, &id)?;
        available(&source)
    }).await
}

#[tauri::command]
pub(crate) async fn browser_environment_export(app: tauri::AppHandle, window: tauri::Window, id: String, selected: Vec<String>) -> Result<Option<ExportReceipt>, String> {
    if !valid_id(&id) { return Err("独立环境编号无效。".into()); }
    validate_selection(&selected)?;
    let default_name = if selected.len() == 1 { &selected[0] } else { "browser-export.tar.gz" };
    let extension = match default_name.rsplit('.').next() { Some("html") => ".html", Some("csv") => ".csv", Some("json") => ".json", _ => ".tar.gz" };
    let Some(file) = app.dialog().file().set_parent(&window).set_file_name(default_name).blocking_save_file() else { return Ok(None); };
    let path = file.into_path().map_err(|_| SAVE_ERROR)?;
    run(move || {
        let state = app.state::<Browser>();
        let _guard = state.gate.lock().unwrap();
        let (root, source, item) = export_source(&app, &id)?;
        let parent = path.parent().ok_or(SAVE_ERROR)?;
        private::parents(parent).map_err(|_| SAVE_ERROR)?;
        let canonical = fs::canonicalize(parent).map_err(|_| SAVE_ERROR)?;
        let app_data = app.path().app_data_dir().map_err(|_| SAVE_ERROR)?;
        let prohibited = [root.parent().and_then(Path::parent).unwrap_or(&root), app_data.as_path()];
        if prohibited.iter().any(|p| canonical.starts_with(p) || fs::canonicalize(p).is_ok_and(|p| canonical.starts_with(p))) {
            return Err("请选择浏览器和应用资料目录以外的位置。".into());
        }
        let filename = path.file_name().and_then(|s| s.to_str()).filter(|s| !s.chars().any(char::is_control)).ok_or(SAVE_ERROR)?;
        let filename = if filename.to_ascii_lowercase().ends_with(extension) { filename.to_owned() } else { format!("{filename}{extension}") };
        let path = canonical.join(&filename);
        let selection: Vec<_> = selected.iter().map(String::as_str).collect();
        let (members, skipped) = collect(&source, &item, &selection)?;
        if members.is_empty() { return Err(READ_ERROR.into()); }
        ensure_stopped(&app, &id, &source)?;
        save_exports(&path, &members, selected.len())?;
        Ok(Some(ExportReceipt { file: filename, skipped: skipped.len() }))
    }).await
}

#[cfg(test)]
mod tests;
