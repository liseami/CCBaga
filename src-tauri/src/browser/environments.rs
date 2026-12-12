// [INPUT]: 显式环境编号、受限配置、本机引擎及资料占用核验；不读取 Claude 身份。
// [OUTPUT]: 显式登记的指纹环境及原装 Brave/Chrome/Edge 长期资料环境；原装只应用代理设置，不冒充完整指纹；外部 Brave 仅登记引用（删除不触碰外部资料）； 可命名长期环境、原生启动/恢复与已有窗口激活、并行和一次性清理；窗口/后台/残留状态及确认退出后清理，不注入说明页或冒用实测结果。
// [POS]: 独立环境边界，不改身份选择、全局启动参数、实测报告、网络或默认浏览器。
// [PROTOCOL]: 变更时更新此头部，然后检查 CLAUDE.md
use super::*;
use crate::identities::private;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
mod defaults;
pub mod export;
pub mod migration;

const MANIFEST: &str = "environment.json";
const FORMAT: u32 = 1;
const START_GRACE_SECONDS: u64 = 30;

#[derive(Default)]
pub struct Environments {
    children: Mutex<HashMap<String, usize>>,
    errors: Mutex<HashMap<String, String>>,
    stopping: AtomicBool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserKind {
    #[default]
    Fingerprint,
    Brave,
    Chrome,
    Edge,
}
impl BrowserKind {
    fn native(self) -> bool { self != Self::Fingerprint }
    fn code(self) -> i32 { match self { Self::Fingerprint => 0, Self::Brave => 1, Self::Chrome => 2, Self::Edge => 3 } }
    fn application(self) -> Result<&'static str, String> { match self {
        Self::Brave => Ok("/Applications/Brave Browser.app"),
        Self::Chrome => Ok("/Applications/Google Chrome.app"),
        Self::Edge => Ok("/Applications/Microsoft Edge.app"),
        Self::Fingerprint => Err("指纹环境使用内置引擎。".into()),
    }}
    fn executable(self) -> Result<&'static str, String> { match self {
        Self::Brave => Ok("Brave Browser"), Self::Chrome => Ok("Google Chrome"), Self::Edge => Ok("Microsoft Edge"),
        Self::Fingerprint => Err("指纹环境使用内置引擎。".into()),
    }}
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Environment {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    profiles: Vec<migration::BrowserProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preview: Option<BrowserKind>,

    format: u32,
    id: String,
    name: String,
    temporary: bool,
    cleanup_pending: bool,
    launched_at: Option<u64>,
    config: Config,
    #[serde(default)]
    browser: BrowserKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    external_profile: Option<PathBuf>,
}

#[derive(Serialize)]
pub struct EnvironmentSummary {
    preview: Option<BrowserKind>,
    id: String,
    name: String,
    temporary: bool,
    running: bool,
    runtime_status: &'static str,
    process_count: Option<u32>,
    visible_window: Option<bool>,
    cleanup_pending: bool,
    error: Option<String>,
    config: Config,
    brave: bool,
    browser: BrowserKind,
    fingerprint_configurable: bool,
    proxy_configurable: bool,
    external_profile: Option<PathBuf>,
    daily: bool,
    source: &'static str,
}

#[derive(Serialize)]
pub struct EnvironmentSnapshot {
    items: Vec<EnvironmentSummary>,
    errors: Vec<EnvironmentIssue>,
}

#[derive(Serialize)]
pub struct EnvironmentIssue {
    id: String,
    error: String,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn name(value: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > 80 || value.chars().any(char::is_control) {
        return Err("环境名称须为 1–80 个字符且不能包含控制字符。".into());
    }
    Ok(value.into())
}

fn environments_root(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    Ok(root(app)?.join("environments"))
}

fn directory(root: &Path, id: &str) -> Result<PathBuf, String> {
    if !valid_id(id) {
        return Err("独立环境编号无效。".into());
    }
    let path = root.join(id);
    profile::check_path(root, &path)?;
    private::parents(&path)?;
    Ok(path)
}

fn load(root: &Path, id: &str) -> Result<Environment, String> {
    use std::io::Read;
    let dir = directory(root, id)?;
    private::safe(&dir)?;
    let path = dir.join(MANIFEST);
    private::safe(&path)?;
    let mut bytes = Vec::new();
    fs::File::open(&path)
        .map_err(|_| "无法读取独立环境。")?
        .take(65_537)
        .read_to_end(&mut bytes)
        .map_err(|_| "无法读取独立环境。")?;
    if bytes.len() > 65_536 {
        return Err("独立环境配置过大。".into());
    }
    let value: Environment =
        serde_json::from_slice(&bytes).map_err(|_| "独立环境配置损坏，未覆盖。")?;
    if value.format != FORMAT
        || value.id != id
        || name(&value.name)? != value.name
        || value.config.seed == 0
    {
        return Err("独立环境配置无效，未修改资料。".into());
    }
    if value.external_profile.is_some() && (value.browser != BrowserKind::Brave || value.temporary || value.cleanup_pending || value.launched_at.is_some()) {
        return Err("外部引用不能使用一次性或自动清理状态。".into());
    }
    if let Some(path) = &value.external_profile { external_path_shape(path)?; }
    migration::validate(&value)?;
    config::proxy(&value.config.proxy)?;
    Ok(value)
}

fn save(root: &Path, value: &Environment) -> Result<(), String> {
    let dir = directory(root, &value.id)?;
    private::safe(&dir)?;
    let file = dir.join(MANIFEST);
    profile::check_path(root, &file)?;
    private::write(
        &file,
        &serde_json::to_vec_pretty(value).map_err(|_| "环境配置编码失败。")?,
    )
}

fn inventory(root: &Path) -> Result<(Vec<Environment>, Vec<EnvironmentIssue>), String> {
    profile::check_path(root, root)?;
    if !root.exists() {
        return Ok((Vec::new(), Vec::new()));
    }
    private::safe(root)?;
    let mut items = Vec::new();
    let mut errors = Vec::new();
    for entry in fs::read_dir(root).map_err(|_| "无法读取独立环境列表。")? {
        let entry = entry.map_err(|_| "无法读取独立环境列表。")?;
        let id = entry.file_name().to_string_lossy().into_owned();
        if valid_id(&id) {
            match load(root, &id) {
                Ok(value) => items.push(value),
                Err(error) => errors.push(EnvironmentIssue { id, error }),
            }
        }
    }
    items.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    Ok((items, errors))
}

fn list(root: &Path) -> Result<Vec<Environment>, String> {
    inventory(root).map(|(items, _)| items)
}

fn create(
    root: &Path,
    label: &str,
    temporary: bool,
    config: Option<Config>,
    machine: &Machine,
) -> Result<Environment, String> {
    create_registered(root, label, temporary, config, machine, None)
}

fn create_registered(root: &Path, label: &str, temporary: bool, config: Option<Config>, machine: &Machine, external: Option<&Path>) -> Result<Environment, String> {
    let browser = if external.is_some() { BrowserKind::Brave } else { BrowserKind::Fingerprint };
    create_with_browser(root, label, temporary, config, machine, external, browser)
}

fn create_with_browser(root: &Path, label: &str, temporary: bool, config: Option<Config>, machine: &Machine, external: Option<&Path>, browser: BrowserKind) -> Result<Environment, String> {
    if external.is_some() && temporary { return Err("外部引用不能使用一次性或自动清理状态。".into()); }
    let name = name(label)?;
    let used: HashSet<u32> = list(root)?.iter().map(|e| e.config.seed).collect();
    let config = match config {
        Some(config) => config,
        None => {
            let mut config = Config::default();
            // Only new independent fingerprint environments opt into seeded Canvas/layout.
            // Existing manifests, explicit configurations and the identity-linked default stay unchanged.
            if !browser.native() {
                config.native_graphics = false;
                config.seeded_media = cfg!(all(target_os = "macos", target_arch = "aarch64"));
            }
            // Generate rather than reuse the same default seed for every environment.
            loop {
                let random = server::nonce()?;
                config.seed =
                    u32::from_str_radix(&random[..8], 16).map_err(|_| "无法创建环境种子。")?;
                if config.seed != 0 && !used.contains(&config.seed) {
                    break;
                }
            }
            config
        }
    };
    config.validate(machine)?;
    let id = server::nonce()?[..32].to_string();
    let dir = directory(root, &id)?;
    private::directory(root)?;
    private::create_directory(&dir)?;
    let value = Environment {
        profiles: Vec::new(), preview: None,
        format: FORMAT,
        id,
        name,
        temporary,
        cleanup_pending: false,
        launched_at: None,
        config,
        browser,
        external_profile: external.map(Path::to_path_buf),
    };
    if let Err(error) = save(root, &value) {
        let _ = fs::remove_dir(&dir);
        return Err(error);
    }
    Ok(value)
}

fn create_kind(root: &Path, label: &str, temporary: bool, config: Option<Config>, machine: &Machine, browser: BrowserKind) -> Result<Environment, String> {
    if browser.native() && temporary { return Err("原装浏览器目前仅支持长期独立环境。".into()); }
    create_with_browser(root, label, temporary, config, machine, None, browser)
}

fn validate_brave_profile(path: &Path) -> Result<(), String> {
    if !path.is_absolute() || path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err("Brave 资料目录必须是绝对路径。".into());
    }
    private::parents(path)?;
    private::safe(path)?;
    for child in [path.join("Default"), path.join("Local State")] {
        profile::check_path(path, &child)?;
        private::safe(&child)?;
    }
    if !path.is_dir() || !path.join("Default").is_dir() || !path.join("Local State").is_file() {
        return Err("请选择包含 Default 与 Local State 的 Brave 资料目录。".into());
    }
    Ok(())
}

// External profiles are never owned by this catalog. Only ordinary absolute, canonical paths
// are registered; metadata checks do not read Local State, Preferences or credentials.
fn external_path_shape(path: &Path) -> Result<(), String> {
    if !path.is_absolute() || path.components().any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::CurDir)) {
        return Err("外部资料目录必须是规范绝对路径。".into());
    }
    Ok(())
}

fn environment_profile(root: &Path, item: &Environment) -> Result<PathBuf, String> {
    match &item.external_profile {
        Some(path) => { validate_brave_profile(path)?; Ok(path.clone()) },
        None => migration::path(root, item, item.browser),
    }
}

fn register_external(root: &Path, label: &str, path: &Path, daily: &Path) -> Result<Environment, String> {
    external_path_shape(path)?;
    validate_brave_profile(path)?;
    if fs::canonicalize(path).map_err(|_| "无法核验外部目录。")? != path || path == daily || path.starts_with(root) {
        return Err("不能重复引用日常浏览器、托管资料或路径别名。".into());
    }
    let (items, issues) = inventory(root)?;
    if !issues.is_empty() { return Err("先处理损坏的登记，避免重复引用。".into()); }
    for item in &items {
        let existing = item.external_profile.clone().unwrap_or(directory(root, &item.id)?.join("profile"));
        if existing == path || fs::canonicalize(&existing).ok().as_deref() == Some(path) {
            return Err("该资料目录已经登记。".into());
        }
    }
    // Write the complete external manifest once, atomically. No intermediate owned/fingerprint
    // entry may remain launchable if persistence fails.
    create_registered(root, label, false, None, &config::machine()?, Some(path))
}

fn daily_profile(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    Ok(app.path().home_dir().map_err(|_| "用户目录不可用。")?.join("Library/Application Support/BraveSoftware/Brave-Browser"))
}

fn require_mutable_target(id: &str) -> Result<(), String> {
    if id == "daily" { return Err("日常 Brave 不提供关闭、清理、删除或配置修改。".into()); }
    Ok(())
}

fn daily_launch_arguments() -> Vec<&'static str> { vec!["-a", "/Applications/Brave Browser.app"] }

fn open_daily_brave(app: &tauri::AppHandle) -> Result<(), String> {
    let path = daily_profile(app)?;
    private::parents(&path)?;
    if path.exists() && profile::brave_action(&path, "activate")? { return Ok(()); }
    if !Path::new("/Applications/Brave Browser.app/Contents/MacOS/Brave Browser").is_file() {
        return Err("未找到原 Brave 程序，未改用其他内核。".into());
    }
    if !Command::new("/usr/bin/open").args(daily_launch_arguments()).status().map_err(|_| "Brave 启动失败。")?.success() { return Err("Brave 启动失败。".into()); }
    for _ in 0..60 {
        if profile::brave_action(&path, "running")? { return Ok(()); }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err("已发送正常启动请求，尚未确认日常 Brave 实例；未将其他环境视为日常浏览器。".into())
}

#[tauri::command]
pub async fn browser_environment_reference(app: tauri::AppHandle, name: String, path: String) -> Result<EnvironmentSnapshot, String> {
    run(move || {
        let browser = app.state::<Browser>(); let _guard = browser.gate.lock().unwrap();
        register_external(&environments_root(&app)?, &name, Path::new(&path), &daily_profile(&app)?)?;
        snapshot(&app)
    }).await
}

fn brave_launch_arguments(path: &Path) -> Vec<String> {
    vec!["-n".into(), "-a".into(), "/Applications/Brave Browser.app".into(), "--args".into(),
        format!("--user-data-dir={}", path.display()), "--profile-directory=Default".into(),
        "--no-first-run".into(), "--no-default-browser-check".into(), "--new-window".into(), "brave://newtab/".into()]
}

fn native_launch_arguments(path: &Path, browser: BrowserKind, proxy: &str) -> Result<Vec<String>, String> {
    config::proxy(proxy)?;
    let mut args = vec!["-n".into(), "-a".into(), browser.application()?.into(), "--args".into(),
        format!("--user-data-dir={}", path.display()), "--profile-directory=Default".into(),
        "--no-first-run".into(), "--no-default-browser-check".into(), "--disable-background-mode".into(), "--new-window".into()];
    args.extend(["--force-webrtc-ip-handling-policy=disable_non_proxied_udp".into(), "--disable-non-proxied-udp".into(), "--disable-quic".into()]);
    if !proxy.is_empty() { args.extend(config::proxy_arguments(proxy)); }
    Ok(args)
}

fn open_native_profile(path: &Path, browser: BrowserKind, proxy: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let app = browser.application()?;
        if !Path::new(app).join("Contents/MacOS").join(browser.executable()?).is_file() {
            return Err("未找到所选原装浏览器，未改用其他内核。".into());
        }
        private::directory(path)?;
        let activity = environment_activity(path, browser)?;
        if activity.main_running && profile::native_action(path, browser.code(), "activate")? { return Ok(()); }
        if !activity.main_running && activity.busy() { return Err("后台进程尚未退出，请稍后重试。".into()); }
        if !Command::new("/usr/bin/open").args(native_launch_arguments(path, browser, proxy)?).status().map_err(|_| "浏览器启动失败。")?.success() {
            return Err("浏览器启动失败。".into());
        }
        for _ in 0..100 {
            if profile::native_action(path, browser.code(), "running")? { return Ok(()); }
            std::thread::sleep(Duration::from_millis(50));
        }
        Err("浏览器仍在启动，请刷新状态。".into())
    }
    #[cfg(not(target_os = "macos"))]
    { let _ = (path, browser, proxy); Err("原装浏览器独立环境目前仅支持 macOS。".into()) }
}

fn open_brave_profile(path: &Path) -> Result<(), String> {
    validate_brave_profile(path)?;
    let activity = profile::activity(path, true)?;
    if !activity.main_running && activity.busy() { return Err("后台进程尚未退出，请稍后重新检查。".into()); }
    if activity.main_running && profile::brave_action(path, "activate")? { return Ok(()); }
    #[cfg(target_os = "macos")]
    {
        if !Path::new("/Applications/Brave Browser.app/Contents/MacOS/Brave Browser").is_file() {
            return Err("未找到原 Brave 程序，未改用其他内核。".into());
        }
        if !Command::new("/usr/bin/open").args(brave_launch_arguments(path)).status().map_err(|_| "Brave 启动失败。")?.success() {
            return Err("Brave 启动失败。".into());
        }
        for _ in 0..100 {
            if profile::brave_action(path, "running")? { return Ok(()); }
            std::thread::sleep(Duration::from_millis(50));
        }
        Err("Brave 仍在启动，请刷新状态。".into())
    }
    #[cfg(not(target_os = "macos"))]
    { Err("现有 Brave 接管目前仅支持 macOS。".into()) }
}

fn environment_activity(path: &Path, browser: BrowserKind) -> Result<profile::Activity, String> {
    if browser.native() { profile::native_activity(path, browser.code()) } else { profile::activity(path, false) }
}

fn environment_running(profile: &Path, item: &Environment) -> Result<bool, String> {
    environment_activity(profile, item.browser).map(|a| a.busy())
}

fn owned_child(app: &tauri::AppHandle, id: &str) -> bool {
    app.state::<Environments>()
        .children
        .lock()
        .unwrap()
        .contains_key(id)
}

fn ensure_stopped(app: &tauri::AppHandle, id: &str, profile: &Path) -> Result<(), String> {
    let item = load(&environments_root(app)?, id)?;
    if owned_child(app, id) || environment_running(profile, &item)? {
        return Err("独立环境仍在运行或启动，请先正常退出。".into());
    }
    if starting(&item, now()) {
        return Err("环境启动状态尚未确认，请稍后重试。".into());
    }
    Ok(())
}

fn lifecycle(activity: Option<&profile::Activity>, owned: bool, starting: bool) -> &'static str {
    let Some(a) = activity else { return "unknown"; };
    if a.main_running {
        return match a.visible_window { Some(true) => "open", Some(false) => "background", None => "running" };
    }
    if a.process_count > 0 { return "residual"; }
    if owned { return if starting { "starting" } else { "closing" }; }
    if starting { return "checking"; }
    "stopped"
}

fn snapshot(app: &tauri::AppHandle) -> Result<EnvironmentSnapshot, String> {
    let root = environments_root(app)?;
    // Reading the directory never registers the daily browser or creates an environment.
    let mut items = Vec::new();
    let (environments, errors) = inventory(&root)?;
    for value in environments {
        let result = environment_profile(&root, &value).and_then(|path| environment_activity(&path, value.browser));
        let observation = result.as_ref().ok();
        let runtime_status = lifecycle(observation, owned_child(app, &value.id), starting(&value, now()));
        // Unknown observations must never enable deletion or pretend that an environment stopped.
        let running = runtime_status != "stopped";
        let process_count = observation.map(|a| a.process_count);
        let visible_window = observation.and_then(|a| a.visible_window);
        let error = app
            .state::<Environments>()
            .errors
            .lock()
            .unwrap()
            .get(&value.id)
            .cloned().or_else(|| result.err());
        items.push(EnvironmentSummary {
            preview: value.preview,
            brave: value.browser == BrowserKind::Brave,
            browser: value.browser,
            fingerprint_configurable: !value.browser.native(),
            proxy_configurable: value.external_profile.is_none(),
            daily: false,
            source: if value.external_profile.is_some() { "原 Brave 外部引用 · 仅登记，不拥有资料" } else if value.browser.native() { "原装浏览器独立资料环境 · 不提供完整指纹配置" } else { "CCBaga 独占指纹环境" },
            external_profile: value.external_profile,
            runtime_status,
            process_count,
            visible_window,
            id: value.id,
            name: value.name,
            temporary: value.temporary,
            running,
            cleanup_pending: value.cleanup_pending,
            error,
            config: value.config,
        });
    }
    Ok(EnvironmentSnapshot { items, errors })
}

fn remove(
    root: &Path,
    id: &str,
    mut stopped: impl FnMut() -> Result<(), String>,
) -> Result<(), String> {
    let load_before_remove = load(root, id)?;
    let dir = directory(root, id)?;
    if load_before_remove.external_profile.is_some() {
        // Deregistration is allowed even while running or when the external disk disappeared.
        // Do not validate, traverse, reset or remove the referenced directory.
        for entry in fs::read_dir(&dir).map_err(|_| "无法检查引用登记。")? {
            let entry = entry.map_err(|_| "无法检查引用登记。")?;
            if entry.file_name() != MANIFEST { return Err("引用登记包含未知文件，未删除。".into()); }
            private::safe(&entry.path())?;
        }
        fs::remove_file(dir.join(MANIFEST)).map_err(|_| "无法解除登记。")?;
        if fs::remove_dir(&dir).is_err() { let _ = save(root, &load_before_remove); return Err("无法解除登记，已保留记录。".into()); }
        private::sync_parent(&dir);
        return Ok(());
    }
    let profiles = migration::folders(&load_before_remove);
    stopped()?;
    // Preflight the entire envelope before deleting any profile data. Unknown entries are retained.
    for entry in fs::read_dir(&dir).map_err(|_| "无法检查独立环境目录。")? {
        let entry = entry.map_err(|_| "无法检查独立环境目录。")?;
        if entry.file_name() != MANIFEST && !profiles.iter().any(|name| entry.file_name() == *name) {
            return Err("独立环境包含未知文件，未删除。".into());
        }
        private::safe(&entry.path())?;
    }
    for folder in profiles {
        let profile = dir.join(folder);
        profile::reset(&profile, &mut stopped, |_, _, _, _| {})?;
        stopped()?;
        if profile.exists() { fs::remove_dir(&profile).map_err(|_| "环境资料未完全删除。")?; }
    }
    private::safe(&dir.join(MANIFEST))?;
    fs::remove_file(dir.join(MANIFEST)).map_err(|_| "环境资料已清理，配置未能删除。")?;
    if fs::remove_dir(&dir).is_err() {
        // Keep a discoverable manifest when a concurrent filesystem change prevents final removal.
        let _ = save(root, &load_before_remove);
        return Err("环境资料已清理，空目录未能删除。".into());
    }
    private::sync_parent(&dir);
    Ok(())
}

fn cleanup(app: &tauri::AppHandle) -> Result<(), String> {
    let root = environments_root(app)?;
    for item in list(&root)? {
        if !cleanup_candidate(&item, now()) {
            continue;
        }
        let profile = environment_profile(&root, &item)?;
        if owned_child(app, &item.id) || environment_running(&profile, &item)? {
            continue;
        }
        let result = remove(&root, &item.id, || ensure_stopped(app, &item.id, &profile));
        let state = app.state::<Environments>();
        let mut errors = state.errors.lock().unwrap();
        match result {
            Ok(()) => {
                errors.remove(&item.id);
            }
            Err(error) => {
                errors.insert(item.id, error);
            }
        }
    }
    Ok(())
}

fn cleanup_candidate(item: &Environment, time: u64) -> bool {
    item.external_profile.is_none()
        && item.temporary
        && item.cleanup_pending
        // A host crash during spawn may precede Chromium's lock. Do not race a fresh launch.
        && !starting(item, time)
}

fn starting(item: &Environment, time: u64) -> bool {
    item.launched_at
        .is_some_and(|started| time.saturating_sub(started) < START_GRACE_SECONDS)
}

fn reap(app: &tauri::AppHandle, id: &str, mut child: std::process::Child) {
    let handle = app.clone();
    let owned_id = id.to_string();
    std::thread::spawn(move || {
        let _ = child.wait();
        let state = handle.state::<Environments>();
        {
            let mut children = state.children.lock().unwrap();
            if let Some(count) = children.get_mut(&owned_id) {
                *count -= 1;
                if *count == 0 {
                    children.remove(&owned_id);
                }
            }
        }
        let browser = handle.state::<Browser>();
        let _guard = browser.gate.lock().unwrap();
        let _ = (|| -> Result<(), String> {
            let root = environments_root(&handle)?;
            let mut item = load(&root, &owned_id)?;
            let profile = environment_profile(&root, &item)?;
            // A relay may have exited while the real browser is still alive.
            if !owned_child(&handle, &owned_id) && !environment_running(&profile, &item)? {
                item.launched_at = None;
                save(&root, &item)?;
                cleanup(&handle)?;
            }
            Ok(())
        })();
    });
}

fn track(app: &tauri::AppHandle, id: &str) {
    *app.state::<Environments>()
        .children
        .lock()
        .unwrap()
        .entry(id.into())
        .or_default() += 1;
}

pub fn monitor(app: tauri::AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(2));
        if app.state::<Environments>().stopping.load(Ordering::Relaxed) {
            break;
        }
        let browser = app.state::<Browser>();
        let Ok(_guard) = browser.gate.try_lock() else {
            continue;
        };
        // Corrupt environments are retained and reported; other environments remain independently cleanable.
        let _ = cleanup(&app);
    });
}

pub fn stop(app: &tauri::AppHandle) {
    app.state::<Environments>()
        .stopping
        .store(true, Ordering::Relaxed);
}

#[tauri::command]
pub async fn browser_environments_read(
    app: tauri::AppHandle,
) -> Result<EnvironmentSnapshot, String> {
    run(move || {
        let browser = app.state::<Browser>();
        let _guard = browser.gate.lock().unwrap();
        snapshot(&app)
    })
    .await
}

#[tauri::command]
pub async fn browser_environment_create(
    app: tauri::AppHandle,
    name: String,
    temporary: bool,
    config: Option<Config>,
    browser: Option<BrowserKind>,
) -> Result<EnvironmentSnapshot, String> {
    run(move || {
        let state = app.state::<Browser>();
        let _guard = state.gate.lock().unwrap();
        #[cfg(not(target_os = "macos"))]
        if browser.unwrap_or_default().native() { return Err("原装浏览器独立环境目前仅支持 macOS。".into()); }
        create_kind(
            &environments_root(&app)?,
            &name,
            temporary,
            config,
            &config::machine()?,
            browser.unwrap_or_default(),
        )?;
        snapshot(&app)
    })
    .await
}

#[tauri::command]
pub async fn browser_environment_rename(
    app: tauri::AppHandle,
    id: String,
    name: String,
) -> Result<EnvironmentSnapshot, String> {
    require_mutable_target(&id)?;
    run(move || {
        let browser = app.state::<Browser>();
        let _guard = browser.gate.lock().unwrap();
        rename(&environments_root(&app)?, &id, &name)?;
        snapshot(&app)
    })
    .await
}

fn rename(root: &Path, id: &str, label: &str) -> Result<(), String> {
    let mut item = load(root, id)?;
    item.name = name(label)?;
    // Display metadata only: do not touch live Chromium preferences or authentication state.
    save(root, &item)
}

#[tauri::command]
pub async fn browser_environment_save(
    app: tauri::AppHandle,
    id: String,
    name: String,
    config: Config,
) -> Result<EnvironmentSnapshot, String> {
    require_mutable_target(&id)?;
    run(move || {
        let browser = app.state::<Browser>();
        let _guard = browser.gate.lock().unwrap();
        let root = environments_root(&app)?;
        let mut item = load(&root, &id)?;
        if item.external_profile.is_some() { return Err("外部引用沿用浏览器原设置。".into()); }
        if item.cleanup_pending {
            return Err("一次性环境已结束使用，请清理后新建。".into());
        }
        if item.preview.is_some() { return Err("请先退出试用浏览器。".into()); }
        ensure_stopped(&app, &id, &environment_profile(&root, &item)?)?;
        item.name = self::name(&name)?;
        if item.browser.native() {
            config::proxy(&config.proxy)?;
            item.config.proxy = config.proxy;
        } else { config.validate(&config::machine()?)?; item.config = config; }
        save(&root, &item)?;
        snapshot(&app)
    })
    .await
}

fn name_profile(profile: &Path, item: &Environment) -> Result<(), String> {
    let prefs = profile.join("Default/Preferences");
    profile::check_path(profile, &prefs)?;
    let mut value: serde_json::Value = serde_json::from_slice(
        &fs::read(&prefs).map_err(|_| "无法读取环境偏好。")?,
    ).map_err(|_| "环境偏好格式无效。")?;
    value["profile"]["name"] = serde_json::json!(item.name);
    // Preserve Chromium's startup/session settings and all saved site state.
    profile::write_json(&prefs, &value)
}

#[derive(Debug, PartialEq)]
enum StartupPlan {
    Google,
    Restore,
    Native,
    Pages(Vec<String>),
}

fn startup_plan_from_values(ordinary: &serde_json::Value, secure: &serde_json::Value) -> Result<StartupPlan, String> {
    let field = |key: &str| secure.pointer(key).or_else(|| ordinary.pointer(key));
    let mode = field("/session/restore_on_startup").map(|v| v.as_u64().ok_or("浏览器启动设置无效，未打开窗口。" )).transpose()?;
    match mode {
        Some(1) => Ok(StartupPlan::Restore),
        Some(4) => {
            let Some(value) = field("/session/startup_urls") else { return Ok(StartupPlan::Google); };
            let urls = value.as_array().ok_or("浏览器启动设置无效，未打开窗口。")?;
            if urls.len() > 128 { return Err("浏览器启动设置无效，未打开窗口。".into()); }
            let mut pages = Vec::new();
            for value in urls {
                let url = value.as_str().ok_or("浏览器启动设置无效，未打开窗口。")?;
                if url.len() > 8192 || url.chars().any(char::is_control) {
                    return Err("浏览器启动设置无效，未打开窗口。".into());
                }
                let parsed = reqwest::Url::parse(url).map_err(|_| "浏览器启动设置无效，未打开窗口。")?;
                if !["http", "https", "file", "chrome", "chrome-extension", "about"].contains(&parsed.scheme()) {
                    return Err("浏览器启动设置无效，未打开窗口。".into());
                }
                pages.push(url.to_string());
            }
            Ok(if pages.is_empty() { StartupPlan::Native } else { StartupPlan::Pages(pages) })
        }
        Some(_) => Ok(StartupPlan::Native),
        None => Ok(StartupPlan::Google),
    }
}

fn startup_plan(profile: &Path) -> Result<StartupPlan, String> {
    use std::io::Read;
    let read = |name: &str| -> Result<serde_json::Value, String> {
        let file = profile.join("Default").join(name);
        profile::check_path(profile, &file)?;
        if !file.exists() { return Ok(serde_json::Value::Null); }
        private::safe(&file)?;
        let mut bytes = Vec::new();
        fs::File::open(&file).map_err(|_| "无法读取浏览器初始设置。")?
            .take(32 * 1024 * 1024 + 1).read_to_end(&mut bytes).map_err(|_| "无法读取浏览器初始设置。")?;
        if bytes.len() > 32 * 1024 * 1024 { return Err("浏览器初始设置文件过大，未修改。".into()); }
        serde_json::from_slice(&bytes).map_err(|_| "浏览器书签或偏好损坏，未覆盖。".into())
    };
    // Only read startup preferences. Never write protected preferences or their MACs.
    startup_plan_from_values(&read("Preferences")?, &read("Secure Preferences")?)
}

fn window_arguments(
    config: &Config,
    machine: &Machine,
    profile: &Path,
    version: &str,
    running_without_window: bool,
    startup: &StartupPlan,
) -> Vec<String> {
    let mut args = config::arguments(config, machine, profile, "", version);
    args.pop();
    args.push("--disable-background-mode".into());
    if running_without_window {
        args.extend(["--new-window".into(), defaults::START_PAGE.into()]);
    } else {
        // macOS Chromium can initialize a process without a visible window when
        // started directly. Create its first window, except when restoring the
        // previous session; an already-visible process returned before this path.
        if !matches!(startup, StartupPlan::Restore) {
            args.push("--new-window".into());
        }
        match startup {
            StartupPlan::Google => args.push(defaults::START_PAGE.into()),
            StartupPlan::Restore => args.push("--restore-last-session".into()),
            StartupPlan::Native => {},
            StartupPlan::Pages(pages) => args.extend(pages.iter().cloned()),
        }
    }
    args
}

fn launch(app: &tauri::AppHandle, id: &str) -> Result<(), String> {
    if id == "daily" { return open_daily_brave(app); }
    let root = environments_root(app)?;
    let mut item = load(&root, id)?;
    let profile = environment_profile(&root, &item)?;
    if item.browser.native() {
        if item.external_profile.is_some() { return open_brave_profile(&profile); }
        // Keep the same startup grace as bundled environments if LaunchServices is delayed.
        item.launched_at = Some(now());
        save(&root, &item)?;
        return open_native_profile(&profile, item.browser, &item.config.proxy);
    }
    let activity = profile::activity(&profile, false)?;
    if !activity.main_running && activity.busy() { return Err("后台进程尚未退出，请稍后重新检查。".into()); }
    let running = activity.main_running;
    if running && profile::activate_window(&profile)? {
        return Ok(());
    }
    if !running {
        ensure_stopped(app, id, &profile)?;
        if item.cleanup_pending {
            return Err("一次性环境已结束使用，请清理后新建。".into());
        }
    }
    let machine = config::machine()?;
    item.config.validate(&machine)?;
    let engine = prepare_engine(app)?;
    let binary = binary(&engine);
    if !binary.is_file() {
        return Err("内置浏览器引擎不可用。".into());
    }
    if !running {
        private::directory(&profile)?;
        profile::preferences(&profile, &item.config, &machine)?;
        name_profile(&profile, &item)?;
        defaults::apply(&profile, || ensure_stopped(app, id, &profile))?;
    }
    item.cleanup_pending = item.temporary;
    item.launched_at = Some(now());
    save(&root, &item)?;
    let startup = if running { StartupPlan::Google } else { startup_plan(&profile)? };
    let args = window_arguments(
        &item.config,
        &machine,
        &profile,
        &version(&engine),
        running,
        &startup,
    );
    // No shell, host launch files or companion report token: each process owns only its profile.
    let mut child = Command::new(binary)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "独立环境启动失败。")?;
    track(app, id);
    app.state::<Environments>()
        .errors
        .lock()
        .unwrap()
        .remove(id);
    if running {
        // Chromium forwards this request to the existing profile process. Reap the relay separately.
        reap(app, id, child);
        return Ok(());
    }
    let result = (|| {
        for _ in 0..100 {
            if profile::running(&profile)? {
                return Ok(());
            }
            if child
                .try_wait()
                .map_err(|_| "无法读取独立环境进程状态。")?
                .is_some()
            {
                return Err("独立环境启动后退出，请检查浏览器引擎。".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Err("独立环境仍在启动，请刷新状态。".to_string())
    })();
    reap(app, id, child);
    result
}

#[tauri::command]
pub async fn browser_environment_launch(
    app: tauri::AppHandle,
    id: String,
) -> Result<EnvironmentSnapshot, String> {
    run(move || {
        let browser = app.state::<Browser>();
        let _guard = browser.gate.lock().unwrap();
        launch(&app, &id)?;
        snapshot(&app)
    })
    .await
}

#[tauri::command]
pub async fn browser_environment_quit(
    app: tauri::AppHandle,
    id: String,
) -> Result<EnvironmentSnapshot, String> {
    require_mutable_target(&id)?;
    run(move || {
        let browser = app.state::<Browser>();
        let _guard = browser.gate.lock().unwrap();
        let root = environments_root(&app)?;
        let mut item = load(&root, &id)?;
        if item.browser.native() {
            let path = environment_profile(&root, &item)?;
            profile::native_action(&path, item.browser.code(), "quit")?;
            for _ in 0..100 {
                if !environment_running(&path, &item)? {
                    if item.external_profile.is_none() { item.launched_at = None; save(&root, &item)?; }
                    return snapshot(&app);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            return Err("当前环境仍有进程未退出，请检查浏览器提示后重试。".into());
        }
        let profile = environment_profile(&root, &item)?;
        if !profile::running(&profile)? && starting(&item, now()) {
            return Err("环境启动状态尚未确认，请稍后重试。".into());
        }
        profile::quit(&profile)?;
        for _ in 0..100 {
            if !owned_child(&app, &id) && !environment_running(&profile, &item)? {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if owned_child(&app, &id) || environment_running(&profile, &item)? {
            return Err("当前环境仍有进程未退出，请检查浏览器提示后重试。".into());
        }
        item.launched_at = None;
        save(&root, &item)?;
        if item.temporary {
            // Explicit normal exit removes the startup grace; failures remain retryable.
            item.launched_at = None;
            item.cleanup_pending = true;
            save(&root, &item)?;
            cleanup(&app)?;
        }
        snapshot(&app)
    })
    .await
}

#[tauri::command]
pub async fn browser_environment_delete(
    app: tauri::AppHandle,
    id: String,
) -> Result<EnvironmentSnapshot, String> {
    require_mutable_target(&id)?;
    run(move || {
        let browser = app.state::<Browser>();
        let _guard = browser.gate.lock().unwrap();
        let root = environments_root(&app)?;
        let item = load(&root, &id)?;
        remove(&root, &id, || migration::all_stopped(&app, &root, &item))?;
        app.state::<Environments>()
            .errors
            .lock()
            .unwrap()
            .remove(&id);
        snapshot(&app)
    })
    .await
}

#[tauri::command]
pub async fn browser_environments_cleanup(
    app: tauri::AppHandle,
) -> Result<EnvironmentSnapshot, String> {
    run(move || {
        let browser = app.state::<Browser>();
        let _guard = browser.gate.lock().unwrap();
        cleanup(&app)?;
        snapshot(&app)
    })
    .await
}

#[cfg(test)]
mod tests;
