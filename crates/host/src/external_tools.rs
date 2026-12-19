#[path = "context_mode_runner.rs"]
pub(crate) mod context_mode;
#[path = "tool_updates.rs"]
mod updates;
#[path = "rtk_runners.rs"]
pub mod runners;
// Host-wide tool intent and standard tool locations. Installers own their artifacts.
use crate::{Store, server::{App, problem}};
use axum::{Json, extract::{State, Path}, response::{IntoResponse, Response}, http::StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use rusqlite::OptionalExtension;
use std::{path::{Path as FsPath, PathBuf}, time::Duration};

pub(crate) fn deck1_path(path: &FsPath) -> bool {
    path.components().any(|part| part.as_os_str() == "deck")
}

pub(crate) fn deck1_reference(value: &str) -> bool {
    value.split(|c: char| c.is_whitespace() || ['\'', '"', '=', ';'].contains(&c))
        .any(|word| word == "deck" || word.ends_with("/deck") || word.contains("/deck/"))
}

pub fn native_executable(path: &FsPath) -> Option<PathBuf> {
    use std::{io::Read, os::unix::fs::{OpenOptionsExt, PermissionsExt}};
    if deck1_path(path) { return None; }
    let target = path.canonicalize().ok()?;
    if deck1_path(&target) { return None; }
    let file = std::fs::OpenOptions::new().read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&target).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 { return None; }
    let mut prefix = Vec::new();
    file.take(32 * 1024).read_to_end(&mut prefix).ok()?;
    if prefix.starts_with(b"#!") {
        let script = String::from_utf8_lossy(&prefix);
        if script.lines().any(|line| {
            let line = line.trim();
            if line.starts_with('#') { return false; }
            line.contains("/deck/") || line.contains("/bin/deck ")
                || line.contains("/bin/deck\"") || line.contains("/bin/deck'")
                || line.starts_with("deck ") || line.contains("exec deck ")
                || line.contains("command deck ") || line.contains("deck runner-launch ")
        }) {
            return None;
        }
    }
    Some(target)
}

pub fn runner_on_path(name: &std::ffi::OsStr) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|dir| dir.is_absolute()).map(|dir| dir.join(name))
        .find(|path| native_executable(path).is_some())
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all="kebab-case")]
pub enum Tool { CodebaseMemory, Rtk, Context7, PlaywrightCli, ContextModeCli }
impl Tool {
    pub const ALL:[Self;5]=[Self::CodebaseMemory,Self::Rtk,Self::Context7,Self::PlaywrightCli,Self::ContextModeCli];
    pub fn executable(self, home:&FsPath)->PathBuf {home.join(".local/bin").join(match self {Self::CodebaseMemory=>"codebase-memory-mcp",Self::Rtk=>"rtk",Self::Context7=>"context7-mcp",Self::PlaywrightCli=>"playwright-cli",Self::ContextModeCli=>"context-mode"})}
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {pub codebase_memory:bool,pub rtk:bool,pub context7:bool}
impl Settings {
    pub fn enabled(&self,t:Tool)->bool {match t {Tool::CodebaseMemory=>self.codebase_memory,Tool::Rtk=>self.rtk,Tool::Context7=>self.context7,Tool::PlaywrightCli|Tool::ContextModeCli=>false}}
    fn set(&mut self,t:Tool,v:bool) {match t {Tool::CodebaseMemory=>self.codebase_memory=v,Tool::Rtk=>self.rtk=v,Tool::Context7=>self.context7=v,Tool::PlaywrightCli|Tool::ContextModeCli=>unreachable!("CLI has no Deck integration switch")}}
}
impl Store {
    pub(crate) fn init_external_tools(&self)->Result<(),String>{
        let settings=self.external_settings()?;
        let exists=self.conn.query_row("SELECT EXISTS(SELECT 1 FROM meta WHERE key='external_tools_v1')",[],|r|r.get::<_,bool>(0)).map_err(|_|"Cannot inspect tool migration")?;
        if exists{return Ok(());}
        self.conn.execute_batch("SAVEPOINT external_tools").map_err(|_|"Cannot begin tool migration")?;
        let result=(||{
            // Preserve intent before removing private selections from new work.
            // Historical revisions and admitted snapshots remain immutable.
            self.set_external(&settings)?;self.select_host_helper(None)?;Ok::<_,String>(())
        })();
        if result.is_ok(){self.conn.execute_batch("RELEASE external_tools").map_err(|_|"Cannot commit tool migration")?;}
        else{let _=self.conn.execute_batch("ROLLBACK TO external_tools; RELEASE external_tools");}
        result
    }
    pub(crate) fn external_settings(&self)->Result<Settings,String>{
        let value=self.conn.query_row("SELECT value FROM meta WHERE key='external_tools_v1'",[],|r|r.get::<_,String>(0)).optional().map_err(|_|"Cannot read tool settings")?;
        if let Some(value)=value {return serde_json::from_str(&value).map_err(|_|"Invalid tool settings".into());}
        // Preserve previous global RTK intent; CBM was automatic, Context7 is opt-in.
        let rtk=self.conn.query_row("SELECT value FROM meta WHERE key='host_rtk'",[],|r|r.get::<_,String>(0)).optional().map_err(|_|"Cannot read RTK selection")?.is_some_and(|v|v!="null");
        Ok(Settings{codebase_memory:true,rtk,context7:false})
    }
    fn set_external(&self,settings:&Settings)->Result<(),String>{
        self.conn.execute("INSERT INTO meta VALUES('external_tools_v1',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[serde_json::to_string(settings).map_err(|_|"Cannot encode tool settings")?]).map_err(|_|"Cannot save tool settings")?;
        Ok(())
    }
}
pub(crate) fn home()->Result<PathBuf,String>{std::env::var_os("HOME").map(PathBuf::from).filter(|p|p.is_absolute()).ok_or("Home unavailable".into())}
pub(crate) fn executable(t:Tool)->Result<PathBuf,String>{native_executable(&t.executable(&home()?)).ok_or("Native tool executable unavailable".into())}
#[derive(Serialize)]
pub struct Status {id:Tool,enabled:bool,installed:bool,version:Option<String>,#[serde(skip_serializing_if = "Option::is_none")] binary_path:Option<PathBuf>,#[serde(skip_serializing_if = "Option::is_none")] managed:Option<bool>,update:updates::Update,runners:Vec<runners::RunnerStatus>}
fn managed_context_mode(home: &FsPath, path: &FsPath) -> bool {
    path == Tool::ContextModeCli.executable(home)
        && native_executable(path).is_some_and(|p| p.starts_with(home.join(".local/lib/node_modules/context-mode")))
}
fn detected_binary(tool: Tool, home: &FsPath) -> Option<PathBuf> {
    let standard = tool.executable(home);
    let native = native_executable(&standard);
    if tool == Tool::ContextModeCli {
        return native.map(|_| standard).or_else(|| runner_on_path(std::ffi::OsStr::new("context-mode")));
    }
    if tool != Tool::PlaywrightCli {
        return native;
    }
    native.map(|_| standard)
        .or_else(|| runner_on_path(std::ffi::OsStr::new("playwright-cli")))
}

async fn version(t:Tool,home:&FsPath)->Option<String>{
    probe_version(t, home, &detected_binary(t, home)?).await
}

async fn probe_version(t: Tool, home: &FsPath, exe: &FsPath) -> Option<String> {
    if t == Tool::ContextModeCli {
        // Some Context Mode releases start the MCP server for --version.
        // Match the npm bin entry without executing an arbitrary PATH candidate.
        let entry = native_executable(exe)?;
        for dir in entry.ancestors().skip(1).take(3) {
            let manifest = dir.join("package.json");
            let Ok(meta) = tokio::fs::symlink_metadata(&manifest).await else { continue };
            if !meta.is_file() || meta.len() > 256 * 1024 { return None; }
            let package: Value = serde_json::from_slice(&tokio::fs::read(&manifest).await.ok()?).ok()?;
            let bin = package["bin"]["context-mode"].as_str().or_else(|| package["bin"].as_str())?;
            if package["name"] != "context-mode" || dir.join(bin).canonicalize().ok()? != entry { return None; }
            return semver::Version::parse(package["version"].as_str()?).ok().map(|v| v.to_string());
        }
        return None;
    }
    if t==Tool::Context7 {
        let body=tokio::fs::read(home.join(".local/lib/node_modules/@upstash/context7-mcp/package.json")).await.ok()?;
        let v:Value=serde_json::from_slice(&body).ok()?;
        return v["version"].as_str().filter(|s|s.len()<80 && !s.chars().any(char::is_control)).map(str::to_owned);
    }
    let mut c=tokio::process::Command::new(exe);c.arg("--version");
    if t == Tool::PlaywrightCli { c.env("NO_UPDATE_NOTIFIER", "1"); }
    let b=run(c,Duration::from_secs(5)).await.ok()?;
    let s=String::from_utf8(b).ok()?;
    let candidate = s.split_whitespace().last().filter(|s|s.len()<80)?;
    if t == Tool::PlaywrightCli {
        semver::Version::parse(candidate).ok()?;
    }
    Some(candidate.to_owned())
}
pub async fn inspect(State(app):State<App>)->Response{
    let settings=match app.store.lock().unwrap().external_settings(){Ok(s)=>s,Err(e)=>return problem(StatusCode::CONFLICT,"tool_settings",e)};
    let home=match home(){Ok(p)=>p,Err(e)=>return problem(StatusCode::CONFLICT,"tool_home",e)};
    let row=|t| {let home=&home;let settings=&settings;async move {
        let binary_path = detected_binary(t, home);
        let v = match &binary_path {
            Some(path) => probe_version(t, home, path).await,
            None => None,
        };
        let update=updates::check(t,v.as_deref(),false).await;
        let runners=if t==Tool::Rtk{runners::statuses(home).await}else{vec![]};
        let managed = (t == Tool::ContextModeCli).then(|| {
            v.is_some() && binary_path.as_deref().is_some_and(|path| managed_context_mode(home, path))
        });
        Status{id:t,managed,enabled:settings.enabled(t),installed:v.is_some(),version:v,binary_path:binary_path.filter(|_| matches!(t,Tool::PlaywrightCli|Tool::ContextModeCli)),update,runners}
    }};
    let statuses = futures_util::future::join_all(Tool::ALL.map(row)).await;
    Json(json!({"api":deck2_shared::API,"tools":statuses})).into_response()
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {api:u32,action:Action,enabled:Option<bool>}
#[derive(Deserialize,Clone,Copy)]
#[serde(rename_all="snake_case")]
enum Action{Install,Update,Enable,CheckUpdates}
// One host-level installer at a time; no Store mutex held during subprocess work.
static INSTALL:tokio::sync::Mutex<()>=tokio::sync::Mutex::const_new(());
pub async fn change(State(app):State<App>,Path(tool):Path<Tool>,Json(r):Json<Request>)->Response{
    if let Some(r)=crate::web_identity::effect_denied(){return r;}
    if r.api!=deck2_shared::API{return problem(StatusCode::BAD_REQUEST,"api","Unsupported API");}
    if !app.persistence_available(){return problem(StatusCode::SERVICE_UNAVAILABLE,"storage","Tool settings are unavailable");}
    let _gate=match INSTALL.try_lock(){Ok(g)=>g,Err(_)=>return problem(StatusCode::CONFLICT,"tool_busy","Another tool change is running")};
    let result=async {
        match r.action {
            Action::Enable=>{
                if matches!(tool,Tool::PlaywrightCli|Tool::ContextModeCli) { return Err("This CLI has no Deck integration switch".into()); }
                let enabled=r.enabled.ok_or("Choose whether the tool is enabled")?;
                let store=app.store.lock().unwrap();let mut settings=store.external_settings()?;settings.set(tool,enabled);store.set_external(&settings)?;
            }
            Action::CheckUpdates=>{
                if r.enabled.is_some(){return Err("Update check cannot change enablement".into());}
                let v=version(tool,&home()?).await;
                updates::check(tool,v.as_deref(),true).await;
            }
            Action::Install|Action::Update=>{
                if r.enabled.is_some(){return Err("Installer request cannot change enablement".into());}
                let target = if matches!(r.action, Action::Update) {
                    let v = version(tool, &home()?).await;
                    let updates::Update::Available { latest } = updates::check(tool, v.as_deref(), false).await else {
                        return Err("No newer version is confirmed. Check for updates and try again.".into());
                    };
                    Some(latest)
                } else { None };
                install(tool, &home()?, target.as_deref()).await?;
                updates::invalidate(tool).await;
            }
        }
        Ok::<_,String>(())
    }.await;
    if let Err(e)=result {return problem(StatusCode::CONFLICT,"tool_change_failed",e);}
    if tool==Tool::CodebaseMemory && !matches!(r.action,Action::CheckUpdates) {
        let roots=app.store.lock().unwrap().projects().unwrap_or_default();
        for p in roots {crate::cbm_automatic::stop(&app,&p.root);}
        crate::cbm_automatic::resume(&app);
    }
    inspect(State(app)).await
}
// A bounded process group, including installer descendants and output drain.
async fn run(command:tokio::process::Command,limit:Duration)->Result<Vec<u8>,String>{
    run_stage(command, limit, false).await
}
async fn run_stage(mut command:tokio::process::Command,limit:Duration,cbm_installer:bool)->Result<Vec<u8>,String>{
    use tokio::io::AsyncReadExt;
    use std::process::Stdio;
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true).process_group(0);
    let mut child=command.spawn().map_err(|_|"Tool command could not start")?;
    let pid=child.id().ok_or("Tool process missing")?;
    struct Group(u32);impl Drop for Group{fn drop(&mut self){unsafe{libc::kill(-(self.0 as i32),libc::SIGKILL);}}}
    let _group=Group(pid);
    let out=child.stdout.take().unwrap();let err=child.stderr.take().unwrap();
    let work=async {
        let mut stdout=vec![];let mut stderr=vec![];
        let mut out=out.take(1024*1024+1);let mut err=err.take(1024*1024+1);
        let (status,a,b)=tokio::join!(child.wait(),out.read_to_end(&mut stdout),err.read_to_end(&mut stderr));
        if a.is_err()||b.is_err()||stdout.len()>1024*1024||stderr.len()>1024*1024{return Err("Tool output exceeded its limit".into());}
        let status = status.map_err(|_| "Tool process unavailable")?;
        if !status.success() {
            let exit = status.code().map_or_else(|| "terminated by signal".into(), |code| format!("exit {code}"));
            let hint = if cbm_installer {
                cbm_failure_hint(&stderr)
            } else {
                "Check the network connection and installer."
            };
            return Err(format!("Command failed ({exit}). {hint}"));
        }
        Ok(stdout)
    };
    tokio::time::timeout(limit,work).await.map_err(|_|"Tool command exceeded its deadline")?
}
// Do not forward raw installer output to the browser. It can contain credentials.
fn cbm_failure_hint(stderr: &[u8]) -> &'static str {
    let error = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    if error.contains("checksum") || error.contains("digest") {
        "Release checksum verification failed. Refresh and retry the official release."
    } else if error.contains("permission denied") || error.contains("install_dir_") || error.contains("world_writable") {
        "Check ownership and permissions of ~/.local/bin."
    } else if error.contains("no space left") {
        "Free disk space on the Deck host."
    } else if error.contains("curl:") || error.contains("wget:") {
        "Release download failed. Check access to GitHub release assets."
    } else if error.contains("archive") || error.contains("tar:") {
        "Release extraction failed. Check the host archive tools and refresh."
    } else if error.contains("busy") || error.contains("maintenance") {
        "Finish active Codebase Memory work and retry."
    } else {
        "Check the host installation and refresh before retrying."
    }
}

async fn install_cbm(home: &FsPath, target: Option<&str>) -> Result<(), String> {
    // Use one release for the installer, archive and checksums throughout an update.
    let target = target.map(|value| value.strip_prefix('v').unwrap_or(value));
    let tag = target.map(|value| semver::Version::parse(value)
        .map(|version| format!("v{version}")).map_err(|_| "Invalid Codebase Memory release")).transpose()?;
    let source = tag.as_deref().unwrap_or("main");
    let url = format!("https://raw.githubusercontent.com/DeusData/codebase-memory-mcp/{source}/install.sh");
    // Keep socket paths short even with macOS temporary directories. The upstream
    // activation writes shell profiles even with --skip-config, so isolate HOME.
    let dir = tempfile::Builder::new().prefix("d2install-").tempdir_in("/tmp")
        .map_err(|_| "Codebase Memory installer scratch unavailable")?;
    let root = dir.path();
    let path = root.join("install.sh");
    let mut fetch = tokio::process::Command::new("curl");
    fetch.args(["--disable", "--fail", "--silent", "--show-error", "--location", "--proto", "=https",
        "--proto-redir", "=https", "--retry", "2", "--max-time", "30", "--output"])
        .arg(&path).arg(url).current_dir(root);
    run(fetch, Duration::from_secs(35)).await
        .map_err(|e| format!("Codebase Memory installer download failed. {e}"))?;
    let mut command = tokio::process::Command::new("bash");
    command.arg(&path).arg("--skip-config").arg(format!("--dir={}", home.join(".local/bin").display()))
        .env_clear().env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .current_dir(root).env("HOME", root).env("TMPDIR", root)
        .env("XDG_CONFIG_HOME", root.join(".config"))
        .env("XDG_DATA_HOME", root.join(".local/share"))
        .env("XDG_CACHE_HOME", root.join(".cache"))
        .env("CBM_CACHE_DIR", root.join(".cache/codebase-memory-mcp"))
        .env("CBM_RUNTIME_DIR", root).env("XDG_RUNTIME_DIR", root);
    if let Some(tag) = tag {
        command.env("CBM_DOWNLOAD_URL", format!("https://github.com/DeusData/codebase-memory-mcp/releases/download/{tag}"));
    }
    run_stage(command, Duration::from_secs(180), true).await
        .map_err(|e| format!("Codebase Memory installation failed. {e}"))?;
    let installed = version(Tool::CodebaseMemory, home).await
        .ok_or("Cannot verify Codebase Memory in ~/.local/bin. Refresh the installation.")?;
    if semver::Version::parse(installed.trim_start_matches('v')).is_err()
        || target.is_some_and(|expected| expected != installed.trim_start_matches('v')) {
        return Err("Codebase Memory version verification failed. Refresh before retrying.".into());
    }
    Ok(())
}
const PLAYWRIGHT_PACKAGE: &str = "@playwright/cli";

fn npm_installer(home: &FsPath, config: &FsPath, package: &str) -> tokio::process::Command {
    let mut command = tokio::process::Command::new("npm");
    command
        .args(["install", "-g", package])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("npm_config_prefix", home.join(".local"))
        .env("npm_config_registry", "https://registry.npmjs.org/")
        .env("npm_config_userconfig", config.join("user.npmrc"))
        .env("npm_config_globalconfig", config.join("global.npmrc"))
        .env("npm_config_ignore_scripts", "true")
        .current_dir(config);
    command
}

async fn install(t: Tool, home: &FsPath, target: Option<&str>) -> Result<(), String> {
    if t == Tool::CodebaseMemory { return install_cbm(home, target).await; }
    if t == Tool::ContextModeCli {
        let path = t.executable(home);
        let package = home.join(".local/lib/node_modules/context-mode");
        if let Some(existing) = detected_binary(t, home) {
            if !managed_context_mode(home, &existing)
                || probe_version(t, home, &path).await.is_none() {
                return Err("Use the package manager that owns the existing Context Mode CLI, then refresh.".into());
            }
        } else if path.symlink_metadata().is_ok() || package.symlink_metadata().is_ok() {
            return Err("Check the existing Context Mode files under ~/.local before installing.".into());
        }
        let config = tempfile::tempdir().map_err(|_| "Installer scratch unavailable")?;
        let release = match target {
            Some(value) => semver::Version::parse(value).map_err(|_| "Invalid Context Mode release")?.to_string(),
            None => "latest".into(),
        };
        run(npm_installer(home, config.path(), &format!("context-mode@{release}")), Duration::from_secs(180)).await?;
        let version = probe_version(t, home, &path).await;
        if !managed_context_mode(home, &path) || version.is_none()
            || target.is_some_and(|expected| version.as_deref() != Some(expected)) {
            return Err("Cannot verify the requested Context Mode CLI version under ~/.local/bin.".into());
        }
        return Ok(());
    }
    if t == Tool::PlaywrightCli {
        let config = tempfile::tempdir().map_err(|_| "Installer scratch unavailable")?;
        run(npm_installer(home, config.path(), "@playwright/cli@latest"), Duration::from_secs(180)).await?;
        let installed = t.executable(home);
        if native_executable(&installed).is_none() || probe_version(t, home, &installed).await.is_none() {
            return Err("Installer finished but the standard executable could not be detected".into());
        }
        // The installed CLI selects the browser revision that matches its Playwright version.
        let mut browser = tokio::process::Command::new(&installed);
        browser
            .args(["install-browser", "chrome-for-testing"])
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", home)
            .env("NO_UPDATE_NOTIFIER", "1")
            .current_dir(config.path());
        for key in ["XDG_CACHE_HOME", "PLAYWRIGHT_BROWSERS_PATH"] {
            if let Some(value) = std::env::var_os(key) {
                browser.env(key, value);
            }
        }
        return run(browser, Duration::from_secs(300)).await.map(|_| ()).map_err(|error| {
            format!("Playwright CLI was installed but Chrome for Testing setup failed. {error} Run playwright-cli install-browser chrome-for-testing to retry.")
        });
    }
    let mut c;
    let _script;
    if t==Tool::Context7 {
        c=tokio::process::Command::new("npm");
        c.args(["install","--global","--ignore-scripts","--no-audit","--no-fund","--prefix"]).arg(home.join(".local")).arg("@upstash/context7-mcp@latest");
    }else{
        _script=tempfile::tempdir().map_err(|_|"Installer scratch unavailable")?;
        let path=_script.path().join("install.sh");
        // Download only the upstream installer; binary acquisition, checksums and
        // publication belong to that installer, not a Deck release catalog.
        let mut fetch=tokio::process::Command::new("curl");
        fetch.args(["--fail","--silent","--show-error","--location","--proto","=https","--proto-redir","=https","--max-time","30","--output"]).arg(&path).arg("https://raw.githubusercontent.com/rtk-ai/rtk/master/install.sh");
        run(fetch,Duration::from_secs(35)).await?;
        c=tokio::process::Command::new("sh");
        c.arg(path).env("RTK_INSTALL_DIR",home.join(".local/bin"));
    }
    c.env("HOME",home);
    for key in ["CBM_DOWNLOAD_URL","RTK_SKIP_CHECKSUM","RTK_VERSION","NPM_CONFIG_PREFIX","npm_config_prefix"]{c.env_remove(key);}
    run(c,Duration::from_secs(180)).await?;
    if version(t,home).await.is_none(){return Err("Installer finished but the standard executable could not be detected".into());}
    Ok(())
}
/// Use the tool's own standard config; preserve stricter user limits. The
/// watcher shares these native limits, so later additions remain bounded too.
pub(crate) async fn bound_cbm()->Result<(),String>{
    let runtime=tempfile::Builder::new().prefix("d2limits-").tempdir_in("/tmp").map_err(|_|"CBM configuration runtime unavailable")?;
    for (key,maximum) in [("index_max_files",50_000u64),("index_max_source_mb",128u64)] {
        let mut get=tokio::process::Command::new(executable(Tool::CodebaseMemory)?);
        get.args(["config","get",key]).env("CBM_RUNTIME_DIR",runtime.path());
        let value=run(get,Duration::from_secs(10)).await?;
        let text=String::from_utf8(value).map_err(|_|"CBM limit unavailable")?;
        let current=text.trim().parse::<u64>().ok();
        if text.trim()!="off" && current.is_none(){return Err("CBM limit could not be read".into());}
        if current.is_none_or(|n|n==0||n>maximum){
            let mut set=tokio::process::Command::new(executable(Tool::CodebaseMemory)?);
            set.args(["config","set",key,&maximum.to_string()]).env("CBM_RUNTIME_DIR",runtime.path());
            run(set,Duration::from_secs(10)).await?;
        }
    }
    for key in ["auto_watch","watcher_enabled","watch_non_git"] {
        let mut get=tokio::process::Command::new(executable(Tool::CodebaseMemory)?);
        get.args(["config","get",key]).env("CBM_RUNTIME_DIR",runtime.path());
        let value=run(get,Duration::from_secs(10)).await?;
        if String::from_utf8_lossy(&value).trim()!="true" {
            let mut set=tokio::process::Command::new(executable(Tool::CodebaseMemory)?);
            set.args(["config","set",key,"true"]).env("CBM_RUNTIME_DIR",runtime.path());
            run(set,Duration::from_secs(10)).await?;
        }
    }
    Ok(())
}
/// Launch-only overrides. Personal server names and policies are never rewritten.
pub(crate) fn servers(settings:&Settings,home:&FsPath,project:&FsPath,trusted:bool,readonly:bool)->Value{
    let mut entries=serde_json::Map::new();
    for (t,name) in [(Tool::CodebaseMemory,"deck-codebase-memory"),(Tool::Context7,"deck-context7")] {
        let exe=t.executable(home);
        let enabled=trusted && settings.enabled(t) && native_executable(&exe).is_some();
        let mut spec=json!({"command":exe,"args":[],"enabled":enabled,"required":false});
        if t==Tool::CodebaseMemory {spec["env"]=json!({"CBM_ALLOWED_ROOT":project,"PWD":project});}
        if readonly {spec["enabled_tools"]=if t==Tool::Context7{json!(["resolve-library-id","query-docs"])}else{json!(["search_graph","trace_path","get_code_snippet","check_index_coverage","query_graph","get_architecture","search_code","index_status","list_projects"])};}
        entries.insert(name.into(),spec);
    }
    Value::Object(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    fn executable_at(p:&FsPath,body:&str){std::fs::create_dir_all(p.parent().unwrap()).unwrap();std::fs::write(p,body).unwrap();std::fs::set_permissions(p,std::fs::Permissions::from_mode(0o755)).unwrap();}
    // Exercise the production route and installer with an isolated HOME and fake npm.
    #[tokio::test]
    async fn external_tools_playwright_install_and_detection() {
        const CHILD: &str = "DECK_PLAYWRIGHT_INSTALL_FIXTURE";
        let Some(fixture) = std::env::var_os(CHILD) else {
            let dir = tempfile::tempdir().unwrap();
            let bin = dir.path().join("bin");
            executable_at(&bin.join("npm"), r#"#!/bin/sh
set -eu
case "$1" in
    view)
        [ "$2" = @playwright/cli ] && [ "$3" = version ]
        printf '"1.2.3"'
        ;;
    install)
        [ "$npm_config_registry" = https://registry.npmjs.org/ ]
        if [ "$3" = context-mode@2.0.1 ] || [ "$3" = context-mode@2.0.2 ]; then
            echo '{"name":"context-mode","version":"2.0.1","bin":{"context-mode":"cli.mjs"}}' > "$npm_config_prefix/lib/node_modules/context-mode/package.json"
            exit
        fi
        if [ "$3" = context-mode@latest ]; then
            [ "$#" -eq 3 ] && [ "$2" = -g ] && [ "$npm_config_ignore_scripts" = true ] || exit 1
            pkg="$npm_config_prefix/lib/node_modules/context-mode"
            mkdir -p "$pkg" "$npm_config_prefix/bin"
            echo '{"name":"context-mode","version":"2.0.0","bin":{"context-mode":"cli.mjs"}}' > "$pkg/package.json"
            printf '#!/bin/sh\nexit 1\n' > "$pkg/cli.mjs"
            chmod 755 "$pkg/cli.mjs"
            ln -s "$pkg/cli.mjs" "$npm_config_prefix/bin/context-mode"
            exit
        fi
        [ "$#" -eq 3 ] && [ "$2" = -g ] && [ "$3" = @playwright/cli@latest ]
        [ "$npm_config_prefix" = "$HOME/.local" ]
        mkdir -p "$npm_config_prefix/bin"
        cat > "$npm_config_prefix/bin/playwright-cli" <<'CLI'
#!/bin/sh
set -eu
case "$1" in
    --version) printf '1.2.3\n' ;;
    install-browser)
        [ "$#" -eq 2 ] && [ "$2" = chrome-for-testing ] || exit 1
        [ ! -e "$HOME/browser-download-fails" ] || exit 1
        printf 'installed\n' >> "$HOME/browser-installations"
        ;;
    *) exit 1 ;;
esac
CLI
        chmod 755 "$npm_config_prefix/bin/playwright-cli"
        ;;
    *) exit 1 ;;
esac
"#);
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "external_tools::tests::external_tools_playwright_install_and_detection"])
                .env(CHILD, dir.path())
                .env("HOME", dir.path())
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
            return;
        };

        use axum::{body::{Body, to_bytes}, http::Request};
        use tower::ServiceExt;
        let home = PathBuf::from(fixture);
        let app = App::new(Store::open_memory(home.to_str().unwrap()).unwrap(),
            "127.0.0.1:1234".into(), "/missing".into(), None, "admin".into(), "recover".into());
        let router = crate::server::router(app.clone());
        let origin = format!("http://{}", app.host);
        let auth = router.clone().oneshot(Request::post("/auth")
            .header("host", &app.host).header("origin", &origin)
            .body(Body::from(app.issue_launch())).unwrap()).await.unwrap();
        let cookie = auth.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap();
        let playwright = |body: Value| body["tools"].as_array().unwrap().iter()
            .find(|row| row["id"] == "playwright-cli").unwrap().clone();
        let status = router.clone().oneshot(Request::get("/api/tools").header("host", &app.host)
            .header("cookie", cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(status.status(), StatusCode::OK);
        let body = serde_json::from_slice(&to_bytes(status.into_body(), 16384).await.unwrap()).unwrap();
        assert_eq!(playwright(body)["installed"], false);
        let path_binary = home.join("bin/playwright-cli");
        executable_at(&path_binary, "#!/bin/sh\nprintf '2.0.0\\n'\n");
        assert_eq!(detected_binary(Tool::PlaywrightCli, &home), Some(path_binary));

        let request = |action| Request::post("/api/tools/playwright-cli").header("host", &app.host)
            .header("cookie", cookie).header("origin", &origin).header("content-type", "application/json")
            .body(Body::from(json!({"api": deck2_shared::API, "action":action}).to_string())).unwrap();
        let result = router.clone().oneshot(request("install")).await.unwrap();
        let status = result.status();
        let body: Value = serde_json::from_slice(&to_bytes(result.into_body(), 16384).await.unwrap()).unwrap();
        assert_eq!(status, StatusCode::OK, "{body}");
        let row = playwright(body);
        assert_eq!(row["installed"], true);
        assert_eq!(row["version"], "1.2.3");
        let installed = Tool::PlaywrightCli.executable(&home);
        assert_eq!(row["binary_path"], json!(installed));
        assert_eq!(row["update"]["state"], "up_to_date");

        let downloads = home.join("browser-installations");
        assert_eq!(std::fs::read_to_string(&downloads).unwrap(), "installed\n");

        executable_at(&installed, "#!/bin/sh\nprintf '1.2.2\\n'\n");
        let result = router.clone().oneshot(request("update")).await.unwrap();
        assert_eq!(result.status(), StatusCode::OK);
        assert_eq!(std::fs::read_to_string(&downloads).unwrap(), "installed\ninstalled\n");

        std::fs::write(home.join("browser-download-fails"), "").unwrap();
        let result = router.oneshot(request("install")).await.unwrap();
        assert_eq!(result.status(), StatusCode::CONFLICT);
        let cli = Tool::ContextModeCli;
        let external = home.join("bin/context-mode");
        executable_at(&external, "#!/bin/sh\nexit 0\n");
        assert!(install(cli, &home, None).await.is_err());
        assert!(!cli.executable(&home).exists());
        std::fs::remove_file(external).unwrap();
        install(cli, &home, None).await.unwrap();
        assert_eq!(version(cli, &home).await.as_deref(), Some("2.0.0"));
        // A stale package must not be reported as the requested update.
        install(cli, &home, Some("2.0.1")).await.unwrap();
        assert_eq!(version(cli, &home).await.as_deref(), Some("2.0.1"));
        assert!(install(cli, &home, Some("2.0.2")).await.is_err());
    }

    // Protects standard executable identity, read-only tool restrictions and trust.
    // Oracle: no private artifact or personal name is consulted; trust is required.
    #[tokio::test]
    async fn external_tools_detection_and_launch_share_standard_paths(){
        let d=tempfile::tempdir().unwrap();let h=d.path();
        let settings=Settings{codebase_memory:true,rtk:true,context7:true};
        assert!(version(Tool::Rtk,h).await.is_none());
        for t in Tool::ALL {executable_at(&t.executable(h),"#!/bin/sh\nprintf 'fixture 42.0.0\\n'\n");}
        let package=h.join(".local/lib/node_modules/@upstash/context7-mcp");std::fs::create_dir_all(&package).unwrap();std::fs::write(package.join("package.json"),r#"{"version":"42.0.0"}"#).unwrap();
        std::fs::write(h.join(".local/bin/package.json"),r#"{"name":"context-mode","version":"42.0.0","bin":{"context-mode":"context-mode"}}"#).unwrap();
        for t in Tool::ALL {assert_eq!(version(t,h).await.as_deref(),Some("42.0.0"));}
        let selected=servers(&settings,h,h,true,true);
        assert_eq!(selected["deck-codebase-memory"]["command"],Tool::CodebaseMemory.executable(h).to_str().unwrap());
        assert_eq!(selected["deck-context7"]["command"],Tool::Context7.executable(h).to_str().unwrap());
        assert_eq!(selected["deck-codebase-memory"]["env"]["CBM_ALLOWED_ROOT"],json!(h));
        assert_eq!(selected["deck-codebase-memory"]["env"]["PWD"],json!(h));
        assert!(selected.get("codebase-memory").is_none());assert!(selected.get("context7").is_none());
        assert!(!selected["deck-codebase-memory"]["enabled_tools"].as_array().unwrap().contains(&json!("index_repository")));
        assert!(servers(&settings,h,h,false,false).as_object().unwrap().values().all(|v|v["enabled"]==false));
        assert!(servers(&Settings{codebase_memory:false,rtk:false,context7:false},h,h,true,false).as_object().unwrap().values().all(|v|v["enabled"]==false));
    }
    // Protects install/update from writing user shell profiles. The fake upstream
    // installer deliberately writes all profiles under its HOME. Oracle: existing
    // bytes/mtimes and absent profiles in the target home survive both actions.
    #[tokio::test]
    async fn external_tools_cbm_installer_keeps_profiles_untouched(){
        const CHILD:&str="DECK_TEST_INSTALLER_HOME";
        if std::env::var_os(CHILD).is_none(){
            let d=tempfile::tempdir().unwrap();
            let installer=d.path().join("installer.sh");
            std::fs::write(&installer,r#"#!/bin/bash
set -eu
for p in .bashrc .bash_profile .profile .zshrc; do echo changed >> "$HOME/$p"; done
for arg in "$@"; do case "$arg" in --dir=*) dest="${arg#--dir=}";; esac; done
mkdir -p "$dest"
printf '#!/bin/sh\nprintf "fixture 42.0.0\\n"\n' > "$dest/codebase-memory-mcp"
chmod 755 "$dest/codebase-memory-mcp"
"#).unwrap();
            executable_at(&d.path().join("bin/curl"),r#"#!/bin/sh
while [ "$1" != "--output" ]; do shift; done
cp "$DECK_TEST_INSTALLER" "$2"
"#);
            let output=std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact","external_tools::tests::external_tools_cbm_installer_keeps_profiles_untouched","--nocapture","--test-threads=1"])
                .env(CHILD,d.path()).env("DECK_TEST_INSTALLER",installer).env("HOME",d.path())
                .env("PATH",format!("{}:/usr/bin:/bin",d.path().join("bin").display())).output().unwrap();
            assert!(output.status.success(),"{}\n{}",String::from_utf8_lossy(&output.stdout),String::from_utf8_lossy(&output.stderr));return;
        }
        let root=PathBuf::from(std::env::var_os(CHILD).unwrap());
        let script = PathBuf::from(std::env::var_os("DECK_TEST_INSTALLER").unwrap());
        let original = std::fs::read(&script).unwrap();
        // A failed integrity check must be distinguishable from a failed download.
        // Installer output may include private paths and credentials.
        std::fs::write(&script, "echo 'error: CHECKSUM MISMATCH private-sentinel' >&2\nexit 1\n").unwrap();
        let error = install(Tool::CodebaseMemory, &root, None).await.unwrap_err();
        assert!(error.to_lowercase().contains("checksum") && !error.contains("private-sentinel"), "{error}");
        std::fs::write(&script, original).unwrap();
        let stale = install_cbm(&root, Some("43.0.0")).await.unwrap_err();
        assert!(stale.contains("version verification"), "{stale}");
        for present in [true,false]{
            let home=root.join(if present{"existing"}else{"absent"});std::fs::create_dir(&home).unwrap();
            let profiles=[".bashrc",".bash_profile",".profile",".zshrc"];
            if present {for p in profiles{std::fs::write(home.join(p),"sentinel\n").unwrap();}}
            let capture=||profiles.map(|p|{let p=home.join(p);p.exists().then(||(std::fs::read(&p).unwrap(),p.metadata().unwrap().modified().unwrap()))});
            let before=capture();
            for target in [None, Some("v42.0.0")] {install_cbm(&home, target).await.unwrap();assert_eq!(capture(),before);assert_eq!(version(Tool::CodebaseMemory,&home).await.as_deref(),Some("42.0.0"));}
        }
    }

    // Protects migration without rewriting historical project selections or receipts.
    // Oracle: the prior global RTK switch survives first open, then the new global
    // selections survive restart independently of changes to old metadata.
    #[test]
    fn external_tools_migration_preserves_old_state_and_global_intent(){
        let d=tempfile::tempdir().unwrap();let path=d.path().join("state.db");let project=d.path().to_str().unwrap();
        let mut store=Store::open(&path,project).unwrap();
        let other=d.path().join("other");std::fs::create_dir(&other).unwrap();store.register_project(other.to_str().unwrap()).unwrap();
        store.select_host_helper(Some(crate::managed_tools::release("1.2.0").unwrap().selection)).unwrap();
        store.conn.execute("DELETE FROM meta WHERE key='external_tools_v1'",[]).unwrap();
        let before=store.configuration_for(project).unwrap();let sessions=store.sessions().unwrap().len();
        drop(store);
        let store=Store::open(&path,project).unwrap();let s=store.external_settings().unwrap();
        assert!(s.rtk && s.codebase_memory && !s.context7);
        assert!(store.configuration_for(project).unwrap().helper.is_none(),"new work must not retain a private RTK selection");
        let historical:String=store.conn.query_row("SELECT body FROM configurations WHERE revision=?1",[before.revision],|r|r.get(0)).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&historical).unwrap(),serde_json::to_value(&before).unwrap());
        assert_eq!(store.sessions().unwrap().len(),sessions);
        store.set_external(&Settings{codebase_memory:false,rtk:false,context7:true}).unwrap();drop(store);
        let store=Store::open(&path,project).unwrap();let s=store.external_settings().unwrap();
        assert!(!s.rtk && !s.codebase_memory && s.context7);
        assert_eq!(store.conn.query_row("PRAGMA quick_check",[],|r|r.get::<_,String>(0)).unwrap(),"ok");
    }
    // Protects bounded installer execution and cancellation of descendant pipes.
    // Oracle: a stalled command cannot block an HTTP worker or retain authority.
    #[tokio::test]
    async fn external_tools_process_limits(){
        let mut c=tokio::process::Command::new("/bin/sh");c.args(["-c","sleep 30 & wait"]);
        let start=std::time::Instant::now();assert!(run(c,Duration::from_millis(50)).await.unwrap_err().contains("deadline"));assert!(start.elapsed()<Duration::from_secs(3));
        let mut c=tokio::process::Command::new("/bin/sh");c.args(["-c","printf ok"]);assert_eq!(run(c,Duration::from_secs(2)).await.unwrap(),b"ok");
    }
}
