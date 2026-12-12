use super::*;
use flate2::read::GzDecoder;
use std::{collections::BTreeMap, io::Read};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("ccbaga-export-{}", server::nonce().unwrap()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}
impl Drop for Fixture { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }

fn sample() -> Environment {
    serde_json::from_value(json!({"format":1,"id":"a".repeat(32),"name":"大阪样本","temporary":false,"cleanup_pending":false,"launched_at":null,"config":Config::default(),"browser":"fingerprint"})).unwrap()
}

fn contents(path: &Path) -> BTreeMap<String, String> {
    let file = fs::File::open(path).unwrap();
    tar::Archive::new(GzDecoder::new(file)).entries().unwrap().map(|entry| {
        let mut entry = entry.unwrap();
        let name = entry.path().unwrap().to_str().unwrap().to_owned();
        let mut text = String::new();
        assert_eq!(entry.header().mode().unwrap(), 0o600);
        entry.read_to_string(&mut text).unwrap();
        (name,text)
    }).collect()
}

#[test]
fn exports_readable_standard_files_without_secrets_or_overwrite() {
    let fixture = Fixture::new();
    let profile = fixture.0.join("profile");
    let default = profile.join("Default");
    fs::create_dir_all(default.join("Extensions").join("a".repeat(32)).join("1.2_0")).unwrap();
    fs::write(default.join("Bookmarks"), json!({"version":1,"roots":{"bookmark_bar":{"name":"大阪 & <收藏>","type":"folder","children":[{"name":"Read","type":"url","url":"https://example.org/?token=never-export"},{"name":"Do not export","type":"url","url":"javascript:alert(1)"}]}}}).to_string()).unwrap();
    fs::write(default.join("Preferences"), json!({"session":{"startup_urls":["https://example.org/#never-export"]},"private_field":"never-export"}).to_string()).unwrap();
    for name in ["Login Data", "Cookies", "Secure Preferences"] { fs::write(default.join(name), "never-export").unwrap(); }
    let db = Connection::open(default.join("History")).unwrap();
    db.execute_batch("CREATE TABLE urls(id,url,title); CREATE TABLE visits(id,url,visit_time); CREATE TABLE downloads(id,start_time,received_bytes,total_bytes,state); CREATE TABLE downloads_url_chains(id,chain_index,url); INSERT INTO urls VALUES(1,'https://example.org/story?token=never-export','=SUM(1,2)'); INSERT INTO visits VALUES(1,1,11644473601000000); INSERT INTO downloads VALUES(1,11644473602000000,3,3,1); INSERT INTO downloads_url_chains VALUES(1,0,'https://example.org/file');").unwrap();
    drop(db);
    let (members, skipped) = collect(&profile, &sample(), &FILES).unwrap();
    assert!(skipped.is_empty());
    let path = fixture.0.join("example.tar.gz");
    save_archive(&path, &members).unwrap();
    let out = contents(&path);
    assert_eq!(out.keys().cloned().collect::<Vec<_>>(), ["bookmarks.html", "downloads.csv", "environment.json", "extensions.json", "history.csv", "preferences.json"]);
    assert!(out["bookmarks.html"].contains("大阪 &amp; &lt;收藏&gt;"));
    assert!(out["bookmarks.html"].contains("HREF=\"https://example.org/\""));
    assert!(!out["bookmarks.html"].contains("javascript:"));
    assert!(out["history.csv"].contains("\"'=SUM(1,2)\",\"1970-01-01T00:00:01Z\"\r\n"));
    assert!(out["downloads.csv"].contains("https://example.org/file"));
    assert!(out["extensions.json"].contains("1.2_0"));
    assert!(out.values().all(|v| !v.contains("never-export")));
    assert!(save_archive(&path, &Vec::new()).is_err());
    assert_eq!(contents(&path), out);
    assert!(!default.join("History-shm").exists());
    assert!(fs::read_dir(&fixture.0).unwrap().all(|x| !x.unwrap().file_name().to_string_lossy().starts_with(".ccbaga-export-")));
}

#[test]
fn reports_pending_history_journal_and_refuses_linked_bookmarks() {
    let fixture = Fixture::new();
    let default = fixture.0.join("Default");
    fs::create_dir(&default).unwrap();
    fs::write(default.join("History"), "dummy").unwrap();
    fs::write(default.join("History-wal"), "pending").unwrap();
    let (members, skipped) = collect(&fixture.0, &sample(), &["environment.json", "bookmarks.html", "history.csv", "downloads.csv", "extensions.json"]).unwrap();
    assert_eq!(skipped, ["history.csv", "downloads.csv", "bookmarks.html"]);
    assert_eq!(members.len(), 2);
    #[cfg(unix)] {
        let link = default.join("Bookmarks");
        std::os::unix::fs::symlink(default.join("History"), link).unwrap();
        assert!(collect(&fixture.0, &sample(), &["environment.json", "bookmarks.html", "history.csv", "downloads.csv", "extensions.json"]).is_err());
    }
}


#[test]
fn selecting_a_leaf_writes_its_native_format_without_reading_other_files() {
    let fixture = Fixture::new();
    let default = fixture.0.join("Default");
    fs::create_dir(&default).unwrap();
    fs::write(default.join("Bookmarks"), r#"{"version":1,"roots":{"bookmark_bar":{"name":"Check","type":"folder","children":[{"name":"Example","type":"url","url":"https://example.org/notes"}]}}}"#).unwrap();
    fs::write(default.join("Preferences"), b"not valid JSON").unwrap();
    fs::write(default.join("History"), b"not a database").unwrap();
    assert_eq!(available(&fixture.0).unwrap().len(), 6);
    assert!(validate_selection(&[]).is_err());
    assert!(validate_selection(&["Bookmarks".into()]).is_err());
    assert!(validate_selection(&["bookmarks.html".into(), "bookmarks.html".into()]).is_err());
    let (only, skipped) = collect(&fixture.0, &sample(), &["bookmarks.html"]).unwrap();
    assert!(skipped.is_empty());
    assert_eq!(only.len(), 1);
    let file = fixture.0.join("check.html");
    save_exports(&file, &only, 1).unwrap();
    assert!(fs::read_to_string(&file).unwrap().contains("<!DOCTYPE NETSCAPE-Bookmark-file-1>"));
    let (two, skipped) = collect(&fixture.0, &sample(), &["bookmarks.html", "environment.json"]).unwrap();
    assert!(skipped.is_empty());
    let bundle = fixture.0.join("two.tar.gz");
    save_exports(&bundle, &two, 2).unwrap();
    assert_eq!(contents(&bundle).keys().cloned().collect::<Vec<_>>(), ["bookmarks.html", "environment.json"]);
}
