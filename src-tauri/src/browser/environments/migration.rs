use super::*;

// The first entry owns the legacy "profile" directory. Other names are fixed, never user input.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BrowserProfile {
    browser: BrowserKind,
    seed: u32,
    initialized: bool,
    trial_launch: Option<u64>,
}

pub(super) fn folder(item: &Environment, browser: BrowserKind) -> &'static str {
    if item
        .profiles
        .first()
        .map(|p| p.browser)
        .unwrap_or(item.browser)
        == browser
    {
        return "profile";
    }
    match browser {
        BrowserKind::Chrome => "profile-chrome",
        BrowserKind::Edge => "profile-edge",
        BrowserKind::Brave => "profile-brave",
        BrowserKind::Fingerprint => "profile-fingerprint",
    }
}

pub(super) fn folders(item: &Environment) -> Vec<&'static str> {
    if item.profiles.is_empty() {
        return vec!["profile"];
    }
    item.profiles
        .iter()
        .map(|p| folder(item, p.browser))
        .collect()
}

pub(super) fn path(
    root: &Path,
    item: &Environment,
    browser: BrowserKind,
) -> Result<PathBuf, String> {
    let dir = directory(root, &item.id)?;
    let profile = dir.join(folder(item, browser));
    profile::check_path(&dir, &profile)?;
    Ok(profile)
}

pub(super) fn validate(item: &Environment) -> Result<(), String> {
    if item.profiles.is_empty() && item.preview.is_none() {
        return Ok(());
    }
    let mut kinds = HashSet::new();
    let ready = |browser| {
        item.profiles
            .iter()
            .any(|p| p.browser == browser && p.initialized)
    };
    if item.temporary
        || item.external_profile.is_some()
        || !ready(item.browser)
        || item
            .profiles
            .iter()
            .any(|p| !kinds.insert(p.browser.code()) || p.seed == 0)
        || item
            .preview
            .is_some_and(|kind| kind == item.browser || !kind.native() || !ready(kind))
    {
        return Err("浏览器迁移记录无效。".into());
    }
    Ok(())
}

pub(super) fn all_stopped(
    app: &tauri::AppHandle,
    root: &Path,
    item: &Environment,
) -> Result<(), String> {
    ensure_stopped(app, &item.id, &environment_profile(root, item)?)?;
    for entry in &item.profiles {
        if entry.browser != item.browser
            && (recent(entry.trial_launch)
                || environment_activity(&path(root, item, entry.browser)?, entry.browser)?.busy())
        {
            return Err("请先退出试用浏览器。".into());
        }
    }
    Ok(())
}

fn recent(time: Option<u64>) -> bool {
    time.is_some_and(|t| now().saturating_sub(t) < START_GRACE_SECONDS)
}

// Seed only a fresh target. Browser-specific databases, credentials and sync metadata
// are deliberately outside the bookmark formats shared by the supported Chromium browsers.
fn initialize(root: &Path, item: &Environment, target: BrowserKind) -> Result<(), String> {
    let source = path(root, item, item.browser)?;
    let target_dir = path(root, item, target)?;
    private::directory(&target_dir)?;
    let bookmarks = source.join("Default/Bookmarks");
    let Some(data) = defaults::read(&source, &bookmarks)? else {
        return Ok(());
    };
    if data["version"] != 1 || !data["roots"].is_object() {
        return Err("书签格式无效。".into());
    }
    let portable = serde_json::json!({"version":1,"roots":data["roots"]});
    let default = target_dir.join("Default");
    private::directory(&default)?;
    private::write(
        &default.join("Bookmarks"),
        &serde_json::to_vec(&portable).map_err(|_| "书签格式无效。")?,
    )
}

pub(super) fn prepare(
    root: &Path,
    item: &mut Environment,
    target: BrowserKind,
) -> Result<usize, String> {
    if item.profiles.is_empty() {
        item.profiles.push(BrowserProfile {
            browser: item.browser,
            seed: item.config.seed,
            initialized: true,
            trial_launch: None,
        });
    }
    let index = match item.profiles.iter().position(|p| p.browser == target) {
        Some(index) => index,
        None => {
            let dest = path(root, item, target)?;
            if !matches!(fs::symlink_metadata(dest), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
            {
                return Err("目标资料目录已有未登记内容。".into());
            }
            item.profiles.push(BrowserProfile {
                browser: target,
                seed: item.config.seed,
                initialized: false,
                trial_launch: None,
            });
            save(root, item)?;
            item.profiles.len() - 1
        }
    };
    if !item.profiles[index].initialized {
        initialize(root, item, target)?;
        item.profiles[index].initialized = true;
        save(root, item)?;
    }
    Ok(index)
}

pub(super) fn commit(root: &Path, item: &mut Environment, index: usize) -> Result<(), String> {
    let source = item
        .profiles
        .iter_mut()
        .find(|p| p.browser == item.browser)
        .ok_or("浏览器迁移记录无效。")?;
    source.seed = item.config.seed;
    let target = &mut item.profiles[index];
    item.browser = target.browser;
    item.config.seed = target.seed;
    item.launched_at = target.trial_launch.take();
    item.preview = None;
    save(root, item)
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MigrationAction {
    Preview,
    Switch,
    Cancel,
}

#[tauri::command]
pub async fn browser_environment_migrate(
    app: tauri::AppHandle,
    id: String,
    source: BrowserKind,
    target: BrowserKind,
    action: MigrationAction,
) -> Result<EnvironmentSnapshot, String> {
    require_mutable_target(&id)?;
    run(move || {
        let state = app.state::<Browser>();
        let _guard = state.gate.lock().unwrap();
        let root = environments_root(&app)?;
        let mut item = load(&root, &id)?;
        if !cfg!(target_os = "macos")
            || item.external_profile.is_some()
            || item.temporary
            || item.browser != source
            || target == source
            || item.preview.is_some_and(|kind| kind != target)
        {
            return Err("当前环境无法执行此次迁移。".into());
        }
        if matches!(action, MigrationAction::Cancel) {
            if item.preview != Some(target) {
                return Err("当前环境无法执行此次迁移。".into());
            }
            let profile = path(&root, &item, target)?;
            if environment_activity(&profile, target)?.busy() {
                profile::native_action(&profile, target.code(), "quit")?;
                for _ in 0..100 {
                    if !environment_activity(&profile, target)?.busy() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                if environment_activity(&profile, target)?.busy() {
                    return Err("请先退出试用浏览器。".into());
                }
            } else if item
                .profiles
                .iter()
                .any(|p| p.browser == target && recent(p.trial_launch))
            {
                return Err("环境启动状态尚未确认，请稍后重试。".into());
            }
            for p in &mut item.profiles {
                p.trial_launch = None;
            }
            item.preview = None;
            save(&root, &item)?;
        } else {
            ensure_stopped(&app, &id, &environment_profile(&root, &item)?)?;
            if target.native()
                && !Path::new(target.application()?)
                    .join("Contents/MacOS")
                    .join(target.executable()?)
                    .is_file()
            {
                return Err("未找到所选原装浏览器，未改用其他内核。".into());
            }
            if !target.native() {
                if matches!(action, MigrationAction::Preview) {
                    return Err("此浏览器配置仅支持直接切换。".into());
                }
                item.config.validate(&config::machine()?)?;
                if !binary(&prepare_engine(&app)?).is_file() {
                    return Err("内置浏览器引擎不可用。".into());
                }
            }
            let index = prepare(&root, &mut item, target)?;
            if matches!(action, MigrationAction::Preview) {
                if !target.native() {
                    return Err("此浏览器配置仅支持直接切换。".into());
                }
                item.preview = Some(target);
                item.profiles[index].trial_launch = Some(now());
                save(&root, &item)?;
                open_native_profile(&path(&root, &item, target)?, target, &item.config.proxy)?;
            } else {
                commit(&root, &mut item, index)?;

            }
        }
        snapshot(&app)
    })
    .await
}
