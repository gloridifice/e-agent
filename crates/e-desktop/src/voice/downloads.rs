//! One owner for network, staging and resource mutations. The UI only reads snapshots.
use super::*;
use crate::i18n::tr;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::Client;
use ring::signature::{ED25519, UnparsedPublicKey};
use std::{
    collections::VecDeque,
    fs::{self, File},
    sync::Mutex,
};

#[cfg(test)]
mod tests;
const RELEASE: &str = "https://github.com/gloridifice/e-agent/releases/download/voice-v1";
const SENSE: &str = "https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/main";
const TOKENS: u64 = 315894;
const KEY: &str = include_str!("../../assets/voice-release.pub");
const BUNDLE_KEY: Option<&str> = option_env!("E_BUNDLED_VOICE_KEY");
pub const BUNDLED: bool = BUNDLE_KEY.is_some();

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Connecting,
    Downloading,
    Retrying,
    Verifying,
    Installing,
    Paused,
    Cleaning,
    Cancelled,
    Done,
    Failed(String),
    Error(String),
    Checking,
    CleanupFailed(String),
    Current,
    Available(String),
    Removed,
}
#[derive(Clone, Debug)]
pub struct Progress {
    pub model: &'static Model,
    pub phase: Phase,
    pub bytes: u64,
    pub total: u64,
    pub speed: u64,
    pub since: Instant,
}
impl Progress {
    fn new(model: &'static Model, phase: Phase) -> Self {
        Self {
            model,
            phase,
            bytes: 0,
            total: 0,
            speed: 0,
            since: Instant::now(),
        }
    }
    pub fn percent(&self) -> u64 {
        self.bytes
            .saturating_mul(100)
            .checked_div(self.total)
            .unwrap_or(0)
            .min(100)
    }
    pub fn running(&self) -> bool {
        matches!(
            self.phase,
            Phase::Connecting | Phase::Downloading | Phase::Verifying | Phase::Retrying
        )
    }
    pub fn pending(&self) -> bool {
        self.running()
            || matches!(
                self.phase,
                Phase::Paused
                    | Phase::Checking
                    | Phase::Failed(_)
                    | Phase::CleanupFailed(_)
                    | Phase::Cleaning
                    | Phase::Installing
            )
    }
}
#[derive(Clone, Copy, Debug)]
pub enum Action {
    Install,
    Check,
    Pause,
    Cancel,
    Remove,
    Uninstall,
}
struct Request {
    model: &'static Model,
    action: Action,
    mirror: String,
}
#[derive(Clone, Default)]
pub struct Resource {
    pub installed: bool,
    pub ready: bool,
    pub usage: u64,
    pub version: Option<String>,
    pub folder: bool,
}
#[derive(Clone)]
struct State {
    resources: Arc<Mutex<Vec<(&'static str, Resource)>>>,
    value: Arc<Mutex<Option<Progress>>>,
    notify: Sender<()>,
}
impl State {
    fn refresh(&self, dir: &Path) {
        let mut versions = std::collections::HashMap::new();
        let resources = MODELS
            .iter()
            .map(|m| {
                let version = versions
                    .entry(m.engine())
                    .or_insert_with(|| verified_engine(dir, m).ok().map(|(_, v, _)| v));
                (
                    m.id,
                    Resource {
                        installed: m.installed(dir),
                        ready: version.is_some() && m.ready(dir),
                        usage: usage(dir, m),
                        version: version.clone(),
                        folder: dir.is_dir(),
                    },
                )
            })
            .collect();
        *self.resources.lock().unwrap() = resources;
        let _ = self.notify.try_send(());
    }
    fn set(&self, p: &Progress) {
        *self.value.lock().unwrap() = Some(p.clone());
        let _ = self.notify.try_send(());
    }
    fn phase(&self, p: &mut Progress, phase: Phase) {
        p.phase = phase;
        p.since = Instant::now();
        self.set(p);
    }
    fn snapshot(&self) -> Option<Progress> {
        self.value.lock().unwrap().clone()
    }
}
pub struct Manager {
    state: State,
    tx: Sender<Request>,
}
impl Manager {
    pub fn new(dir: PathBuf, demo: bool) -> (Self, async_channel::Receiver<()>) {
        let (notify, events) = async_channel::bounded(1);
        let state = State {
            resources: Default::default(),
            value: Default::default(),
            notify,
        };
        let (tx, rx) = async_channel::bounded::<Request>(1);
        if !demo {
            let state = state.clone();
            std::thread::spawn(move || {
                recover(&dir);
                state.refresh(&dir);
                if let Some(model) = MODELS.iter().find(|m| stage(&dir, m).exists()) {
                    let mut p = Progress::new(model, Phase::Paused);
                    let path = stage(&dir, model);
                    p.bytes = partial_size(&path);
                    p.total = fs::read_to_string(path.join("total"))
                        .ok()
                        .and_then(|n| n.parse().ok())
                        .unwrap_or_default();
                    if path.join("cancelled").exists() {
                        p.phase = Phase::CleanupFailed(
                            tr(
                                "上次清理被中断，请重试。",
                                "Previous cleanup was interrupted. Retry cleanup.",
                            )
                            .into(),
                        );
                    }
                    state.set(&p);
                }
                while let Ok(req) = rx.recv_blocking() {
                    let installing = matches!(req.action, Action::Install);
                    if let Err(e) = run(&dir, &state, &rx, req)
                        && let Some(mut p) = state.snapshot()
                    {
                        let failure = if installing && stage(&dir, p.model).exists() {
                            Phase::Failed(failure_message(&e))
                        } else {
                            Phase::Error(failure_message(&e))
                        };
                        state.phase(&mut p, failure);
                    }
                    state.refresh(&dir);
                }
            });
        }
        (Self { state, tx }, events)
    }
    pub fn resource(&self, m: &Model) -> Resource {
        self.state
            .resources
            .lock()
            .unwrap()
            .iter()
            .find(|(id, _)| *id == m.id)
            .map(|(_, r)| r.clone())
            .unwrap_or_default()
    }
    pub fn snapshot(&self) -> Option<Progress> {
        self.state.snapshot()
    }
    pub fn request(&self, model: &'static Model, action: Action, mirror: String) {
        let _ = self.tx.try_send(Request {
            model,
            action,
            mirror,
        });
    }
}
fn recover(dir: &Path) {
    let Ok(lock) = File::options().write(true).open(dir.join(".manager.lock")) else {
        return;
    };
    if lock.try_lock().is_err() {
        return;
    }
    for engine in ["whisper", "sensevoice"] {
        let backup = dir.join(format!(".previous-{engine}"));
        let dest = dir.join(engine);
        if backup.exists() {
            if dest.exists() {
                let _ = remove(&backup);
            } else {
                let _ = fs::rename(backup, dest);
            }
        }
    }
    for m in MODELS {
        let path = stage(dir, m);
        if path.join("cancelled").exists() {
            let _ = remove(&path);
        }
    }
}
fn stage(dir: &Path, m: &Model) -> PathBuf {
    dir.join(format!(".transfer-{}", m.id))
}
fn partial_size(dir: &Path) -> u64 {
    [
        "engine/e-voice.exe",
        "model/model.int8.onnx",
        "model/tokens.txt",
        "model/weights.bin",
    ]
    .iter()
    .filter_map(|s| dir.join(s).metadata().ok())
    .map(|m| m.len())
    .sum()
}
fn remove(dir: &Path) -> Result<()> {
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        r => Ok(r?),
    }
}
fn cleanup(state: &State, p: &mut Progress, path: &Path, success: Phase) {
    state.phase(p, Phase::Cleaning);
    if path.exists() {
        let _ = fs::write(path.join("cancelled"), []);
    }
    let result = match remove(path) {
        Ok(()) => success,
        Err(e) => Phase::CleanupFailed(e.to_string()),
    };
    state.phase(p, result);
}
fn run(
    dir: &Path,
    state: &State,
    rx: &async_channel::Receiver<Request>,
    req: Request,
) -> Result<()> {
    let m = req.model;
    if let Some(old) = state.snapshot().filter(Progress::pending)
        && old.model != m
    {
        return Ok(());
    }
    if matches!(req.action, Action::Pause) {
        return Ok(());
    }
    if matches!(req.action, Action::Cancel) && !state.snapshot().is_some_and(|p| p.pending()) {
        return Ok(());
    }
    let mut p = Progress::new(
        m,
        if matches!(req.action, Action::Install) {
            Phase::Connecting
        } else {
            Phase::Checking
        },
    );
    state.set(&p);
    fs::create_dir_all(dir)?;
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(".manager.lock"))?;
    lock.try_lock().context(tr(
        "另一个窗口正在管理语音资源。",
        "Another window is managing voice resources.",
    ))?;
    let path = stage(dir, m);
    if let Some(other) = MODELS
        .iter()
        .find(|other| other.id != m.id && stage(dir, other).exists())
    {
        state.set(&Progress::new(other, Phase::Paused));
        return Ok(());
    }
    if matches!(req.action, Action::Install) {
        fs::create_dir_all(&path)?;
    }
    match req.action {
        Action::Cancel => {
            cleanup(state, &mut p, &path, Phase::Cancelled);
            return Ok(());
        }
        Action::Remove | Action::Uninstall => {
            ensure!(
                !path.exists(),
                tr(
                    "请先取消未完成的下载。",
                    "Cancel the unfinished download first."
                )
            );
            let all = matches!(req.action, Action::Uninstall);
            for item in MODELS
                .iter()
                .filter(|x| x.id == m.id || all && x.engine() == m.engine())
            {
                if item.id == "sensevoice" {
                    remove(&dir.join("sensevoice-small"))?;
                } else if item.path(dir).exists() {
                    fs::remove_file(item.path(dir))?;
                }
            }
            if all {
                remove(&dir.join(m.engine()))?;
            }
            state.phase(&mut p, Phase::Removed);
            return Ok(());
        }
        _ => {}
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let task = Transfer {
        dir,
        stage: &path,
        state,
        mirror: &req.mirror,
        client: Client::builder()
            .https_only(true)
            .connect_timeout(Duration::from_secs(12))
            .read_timeout(Duration::from_secs(25))
            .build()?,
    };
    let check = matches!(req.action, Action::Check);
    let result = rt.block_on(interruptible(rx, task.prepare(&mut p, check)));
    match result {
        Ok(Phase::Cancelled) => cleanup(state, &mut p, &path, Phase::Cancelled),
        Ok(Phase::Installing) => {
            state.phase(&mut p, Phase::Installing);
            install(dir, m, &path)?;
            cleanup(state, &mut p, &path, Phase::Done);
        }
        Ok(phase) => state.phase(&mut p, phase),
        Err(e) if e.is::<Corrupt>() || (!check && partial_size(&path) == 0) => {
            cleanup(state, &mut p, &path, Phase::Error(failure_message(&e)))
        }
        Err(e) => return Err(e),
    }
    Ok(())
}

async fn interruptible(
    rx: &async_channel::Receiver<Request>,
    task: impl Future<Output = Result<Phase>>,
) -> Result<Phase> {
    tokio::pin!(task);
    loop {
        tokio::select! {
            biased;
            cmd = rx.recv() => match cmd.map(|c| c.action) {
                Ok(Action::Pause) | Err(_) => return Ok(Phase::Paused),
                Ok(Action::Cancel) => return Ok(Phase::Cancelled),
                _ => continue,
            },
            result = &mut task => return result,
        }
    }
}

fn failure_message(error: &anyhow::Error) -> String {
    if let Some(e) = error.downcast_ref::<reqwest::Error>() {
        if let Some(status) = e.status() {
            return format!(
                "{} (HTTP {})",
                tr(
                    "下载失败，请检查下载源或镜像地址。",
                    "Download failed. Check the source or mirror URL."
                ),
                status.as_u16()
            );
        }
        return if e.is_timeout() {
            tr(
                "下载超时，请重试或更换镜像。",
                "Download timed out. Retry or use another mirror.",
            )
        } else {
            tr(
                "无法连接下载源，请检查网络或镜像地址。",
                "Cannot reach the download source. Check the network or mirror URL.",
            )
        }
        .into();
    }
    error.to_string()
}

#[derive(Debug)]
struct Corrupt;
impl std::fmt::Display for Corrupt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr(
            "语音资源大小或 SHA-256 校验失败，请重新下载。",
            "Voice resource size or SHA-256 mismatch. Download again.",
        ))
    }
}
impl std::error::Error for Corrupt {}
#[derive(Deserialize, Clone)]
struct Asset {
    size: u64,
    sha256: String,
}
#[derive(Deserialize)]
struct Manifest {
    version: String,
    target: String,
    channel: String,
    assets: std::collections::HashMap<String, Asset>,
}
fn asset_name(m: &Model) -> String {
    format!("e-voice-{}-v1-windows-x64.exe", m.engine())
}
fn signed_asset(data: &[u8], sig: &[u8], m: &Model, public_key: &str) -> Result<(String, Asset)> {
    let key = STANDARD.decode(public_key.trim())?;
    let raw = key
        .strip_prefix(&[48, 42, 48, 5, 6, 3, 43, 101, 112, 3, 33, 0])
        .context("Invalid release key")?;
    UnparsedPublicKey::new(&ED25519, raw)
        .verify(data, sig)
        .map_err(|_| {
            anyhow::anyhow!(tr(
                "语音引擎签名验证失败，已阻止安装。",
                "Invalid speech engine signature. Installation blocked."
            ))
        })?;
    let mut manifest: Manifest = serde_json::from_slice(data).context(tr(
        "语音引擎清单格式错误。",
        "Invalid speech engine manifest.",
    ))?;
    ensure!(
        manifest.target == "windows-x64"
            && manifest.channel == "stable"
            && manifest.version.split('.').count() == 3
            && manifest
                .version
                .split('.')
                .all(|n| n.parse::<u32>().is_ok()),
        tr("语音引擎版本不兼容。", "Incompatible engine release.")
    );
    let asset = manifest.assets.remove(&asset_name(m)).context(tr(
        "当前版本未提供兼容的语音引擎。",
        "No compatible voice engine in this release.",
    ))?;
    ensure!(
        asset.size > 0 && asset.size < 512_000_000,
        tr("语音引擎文件大小无效。", "Invalid engine size.")
    );
    Ok((manifest.version, asset))
}
pub fn binary(dir: &Path, m: &Model) -> PathBuf {
    dir.join(m.engine()).join("e-voice.exe")
}
fn receipt(dir: &Path, m: &Model) -> Result<(String, Asset)> {
    let root = dir.join(m.engine());
    let data = fs::read(root.join("latest.json"))?;
    let sig = fs::read(root.join("latest.json.sig"))?;
    signed_asset(&data, &sig, m, KEY).or_else(|err| match BUNDLE_KEY {
        Some(key) => signed_asset(&data, &sig, m, key),
        None => Err(err),
    })
}
fn usage(dir: &Path, m: &Model) -> u64 {
    let mut paths = vec![binary(dir, m)];
    for item in MODELS.iter().filter(|i| i.engine() == m.engine()) {
        paths.push(item.path(dir));
    }
    if m.id == "sensevoice" {
        paths.push(m.path(dir).with_file_name("tokens.txt"));
    }
    paths
        .iter()
        .filter_map(|x| x.metadata().ok())
        .map(|x| x.len())
        .sum()
}
fn hex(hash: Sha256) -> String {
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}
fn digest(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    let mut file = File::open(path)?;
    let mut buf = vec![0; 131072];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(hex(hash))
}
pub(super) fn verified_binary(dir: &Path, m: &Model) -> Result<PathBuf> {
    Ok(verified_engine(dir, m)?.0)
}
fn verified_engine(dir: &Path, m: &Model) -> Result<(PathBuf, String, Asset)> {
    let exe = binary(dir, m);
    let (version, asset) = receipt(dir, m)?;
    ensure!(
        exe.metadata()?.len() == asset.size && digest(&exe)? == asset.sha256,
        tr(
            "已安装的语音引擎校验失败，请在语音设置中重新安装。",
            "Invalid installed engine. Reinstall it in Voice settings."
        )
    );
    Ok((exe.canonicalize()?, version, asset))
}
fn stage_bundle(bundle: &Path, root: &Path, m: &Model, key: &str) -> Result<()> {
    let missing = tr(
        "随附的语音引擎文件缺失，请重新安装应用。",
        "Bundled speech engine files are missing. Reinstall the app.",
    );
    let data = fs::read(bundle.join("latest.json")).context(missing)?;
    let sig = fs::read(bundle.join("latest.json.sig")).context(missing)?;
    let (_, asset) = signed_asset(&data, &sig, m, key)?;
    remove(root)?;
    fs::create_dir_all(root)?;
    let path = root.join("e-voice.exe");
    let size = fs::copy(bundle.join(asset_name(m)), &path).context(missing)?;
    ensure!(
        size == asset.size && digest(&path)? == asset.sha256,
        Corrupt
    );
    fs::write(root.join("latest.json"), data)?;
    fs::write(root.join("latest.json.sig"), sig)?;
    Ok(())
}
fn install(dir: &Path, m: &Model, stage: &Path) -> Result<()> {
    if stage.join("engine").exists() {
        let to = dir.join(m.engine());
        let backup = dir.join(format!(".previous-{}", m.engine()));
        if to.exists() {
            remove(&backup)?;
            fs::rename(&to, &backup)?;
        }
        if let Err(e) = fs::rename(stage.join("engine"), &to) {
            if backup.exists() {
                fs::rename(&backup, &to)?;
            }
            return Err(e.into());
        }
        remove(&backup)?;
    }
    if stage.join("model").exists() {
        if m.id == "sensevoice" {
            let to = dir.join("sensevoice-small");
            remove(&to)?;
            fs::rename(stage.join("model"), to)?;
        } else {
            fs::rename(stage.join("model/weights.bin"), m.path(dir))?;
        }
    }
    Ok(())
}

struct Transfer<'a> {
    dir: &'a Path,
    stage: &'a Path,
    state: &'a State,
    mirror: &'a str,
    client: Client,
}
struct Part {
    url: String,
    path: PathBuf,
    asset: Asset,
}
impl Transfer<'_> {
    fn url(&self, url: &str) -> Result<String> {
        if self.mirror.is_empty() {
            return Ok(url.into());
        }
        let hint = tr(
            "请使用有效的 HTTPS 镜像前缀。",
            "Use a valid HTTPS mirror prefix.",
        );
        let base = url::Url::parse(self.mirror).context(hint)?;
        ensure!(
            base.scheme() == "https"
                && base.username().is_empty()
                && base.password().is_none()
                && base.query().is_none()
                && base.fragment().is_none(),
            hint
        );
        Ok(format!("{}/{}", self.mirror.trim_end_matches('/'), url))
    }
    async fn small(&self, name: &str) -> Result<Vec<u8>> {
        let mut response = self
            .client
            .get(self.url(&format!("{RELEASE}/{name}"))?)
            .send()
            .await?;
        ensure!(
            response.status() != reqwest::StatusCode::NOT_FOUND,
            tr(
                "下载源没有提供语音引擎清单，请检查镜像或稍后重试。",
                "The speech engine manifest is unavailable. Check your mirror or try again later."
            )
        );
        response = response.error_for_status()?;
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                data.len() + chunk.len() <= 131072,
                tr("语音引擎清单过大。", "Speech engine metadata too large.")
            );
            data.extend_from_slice(&chunk);
        }
        Ok(data)
    }
    async fn prepare(&self, p: &mut Progress, check: bool) -> Result<Phase> {
        ensure!(
            cfg!(all(windows, target_arch = "x86_64")),
            tr(
                "本地语音引擎仅支持 Windows x64。",
                "Local speech engines require Windows x64."
            )
        );
        let m = p.model;
        let mut parts = vec![];
        let mut manifest = None;
        let installed = verified_engine(self.dir, m).ok();
        let bundle_key = BUNDLE_KEY.filter(|_| !check && installed.is_none());
        let root = self.stage.join("engine");
        if bundle_key.is_some() {
            remove(&root)?;
        } else if check || installed.is_none() || m.ready(self.dir) || root.exists() {
            let data = self.small("latest.json").await?;
            let sig = self.small("latest.json.sig").await?;
            let (version, asset) = signed_asset(&data, &sig, m, KEY)?;
            let current = installed.is_some_and(|(_, _, a)| a.sha256 == asset.sha256);
            if check {
                return Ok(if current {
                    Phase::Current
                } else {
                    Phase::Available(version)
                });
            }
            if !current {
                if fs::read_to_string(root.join("version")).ok().as_ref() != Some(&version) {
                    remove(&root)?;
                }
                fs::create_dir_all(&root)?;
                fs::write(root.join("version"), &version)?;
                parts.push(Part {
                    url: format!("{RELEASE}/{}", asset_name(m)),
                    path: root.join("e-voice.exe"),
                    asset,
                });
                manifest = Some((root, data, sig));
            } else {
                remove(&root)?;
            }
        }
        if !m.installed(self.dir)
            || m.id == "sensevoice" && !m.path(self.dir).with_file_name("tokens.txt").is_file()
        {
            let root = self.stage.join("model");
            fs::create_dir_all(&root)?;
            let (url, name) = if m.id == "sensevoice" {
                parts.push(Part {
                    url: format!("{SENSE}/tokens.txt"),
                    path: root.join("tokens.txt"),
                    asset: Asset {
                        size: TOKENS,
                        sha256: "f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc"
                            .into(),
                    },
                });
                (format!("{SENSE}/model.int8.onnx"), "model.int8.onnx")
            } else {
                (
                    format!(
                        "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-{}.bin",
                        m.id
                    ),
                    "weights.bin",
                )
            };
            parts.push(Part {
                url,
                path: root.join(name),
                asset: Asset {
                    size: m.size,
                    sha256: m.digest.into(),
                },
            });
        } else {
            remove(&self.stage.join("model"))?;
        }
        p.total = parts.iter().map(|x| x.asset.size).sum();
        fs::write(self.stage.join("total"), p.total.to_string())?;
        let mut base = 0;
        for part in parts {
            for attempt in 0..3 {
                match self.download(p, &part, base).await {
                    Ok(()) => break,
                    Err(e) if attempt < 2 && e.is::<reqwest::Error>() => {
                        self.state.phase(p, Phase::Retrying);
                        tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
                    }
                    Err(e) => return Err(e),
                }
            }
            self.state.phase(p, Phase::Verifying);
            let mut file = File::open(&part.path)?;
            let mut buf = vec![0; 262144];
            let mut hash = Sha256::new();
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hash.update(&buf[..n]);
                tokio::task::yield_now().await;
            }
            ensure!(hex(hash) == part.asset.sha256, Corrupt);
            base += part.asset.size;
        }
        if let Some(key) = bundle_key {
            let bundle = std::env::current_exe()?.with_file_name("voice-bundle");
            stage_bundle(&bundle, &self.stage.join("engine"), m, key)?;
        }
        if let Some((root, data, sig)) = manifest {
            fs::write(root.join("latest.json"), data)?;
            fs::write(root.join("latest.json.sig"), sig)?;
        }
        Ok(Phase::Installing)
    }
    async fn download(&self, p: &mut Progress, part: &Part, base: u64) -> Result<()> {
        let size = part.asset.size;
        let mut offset = part.path.metadata().map_or(0, |x| x.len());
        ensure!(offset <= size, Corrupt);
        p.bytes = base + offset;
        p.speed = 0;
        if offset == size {
            return Ok(());
        }
        self.state.phase(p, Phase::Connecting);
        let mut req = self
            .client
            .get(self.url(&part.url)?)
            .header("Accept-Encoding", "identity");
        if offset > 0 {
            req = req.header("Range", format!("bytes={offset}-"));
        }
        let mut response = req.send().await?.error_for_status()?;
        match response.status().as_u16() {
            200 => offset = 0,
            206 => ensure!(
                response
                    .headers()
                    .get("content-range")
                    .and_then(|v| v.to_str().ok())
                    == Some(&format!("bytes {offset}-{}/{size}", size - 1)),
                Corrupt
            ),
            _ => bail!(tr(
                "下载源返回了意外的响应。",
                "Unexpected download response."
            )),
        }
        ensure!(
            response
                .content_length()
                .is_none_or(|len| len == size - offset),
            Corrupt
        );
        let mut file = File::options()
            .create(true)
            .write(true)
            .append(offset > 0)
            .truncate(offset == 0)
            .open(&part.path)?;
        p.bytes = base + offset;
        self.state.phase(p, Phase::Downloading);
        let mut samples = VecDeque::from([(Instant::now(), p.bytes)]);
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        loop {
            tokio::select! {
                data = response.chunk() => {
                    let Some(chunk) = data? else { break };
                    ensure!(p.bytes + chunk.len() as u64 <= base + size, Corrupt);
                    file.write_all(&chunk)?;
                    p.bytes += chunk.len() as u64;
                }
                _ = tick.tick() => {
                    samples.push_back((Instant::now(), p.bytes));
                    if samples.len() > 17 { samples.pop_front(); }
                    let (at, bytes) = samples[0];
                    p.speed = ((p.bytes - bytes) as f64 / at.elapsed().as_secs_f64().max(0.25)) as u64;
                    self.state.set(p);
                }
            }
        }
        ensure!(
            p.bytes == base + size,
            tr(
                "下载中断，请点击继续下载。",
                "Download interrupted. Resume to retry."
            )
        );
        file.sync_all()?;
        Ok(())
    }
}
