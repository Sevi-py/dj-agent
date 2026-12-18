//! Stem separation jobs. Runs `stems/separate.py` on a Google Colab GPU through the `colab` CLI
//! (or on this machine with the local backend) and stores the results in
//! `<stems_dir>/<track_id>/{vocals,drums,inst}.<ext>`. See `docs/STEMS.md`.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use dj_core::library::StemBackendInfo;
use parking_lot::Mutex;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::watch;

const VOCAL_MODEL: &str = "vocals_mel_band_roformer.ckpt";
const DRUM_MODEL: &str = "htdemucs_ft.yaml";
const STEMS: [&str; 3] = ["vocals", "drums", "inst"];
const FORMATS: [&str; 2] = ["ogg", "flac"];
const MANIFEST: &str = "stems.json";

const REMOTE_ROOT: &str = "/content/djagent";
const READY_MARKER: &str = "DJAGENT_READY";
const MISSING_MARKER: &str = "DJAGENT_MISSING";

const VERSION_TIMEOUT: Duration = Duration::from_secs(15);
const STATUS_TIMEOUT: Duration = Duration::from_secs(60);
const NEW_TIMEOUT: Duration = Duration::from_secs(300);
const SNIPPET_TIMEOUT: Duration = Duration::from_secs(180);
const INSTALL_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const EXEC_TIMEOUT: Duration = Duration::from_secs(40 * 60);
/// Passed to `colab exec --timeout`: longest silence, has to cover a model download.
const EXEC_SILENCE_SECS: u32 = 900;
const LOCAL_TIMEOUT: Duration = Duration::from_secs(3 * 60 * 60);
/// How long `info()` trusts the last `colab status`.
const SESSION_CACHE: Duration = Duration::from_secs(30);
const WATCHDOG_TICK: Duration = Duration::from_secs(30);
/// Only this much of a process's output is kept for error messages.
const OUTPUT_TAIL: usize = 64 * 1024;

const SIGN_IN_HELP: &str =
    "Google Colab is not signed in. Run `colab sessions` once in a terminal to sign in, then try again.";
const STOPPED: &str = "The Colab session was stopped.";

pub type ProgressFn = Arc<dyn Fn(String, f32) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StemBackend {
    Colab,
    Local,
    Offline,
}

#[derive(Debug, Clone)]
pub struct StemConfig {
    pub backend: StemBackend,
    pub colab_bin: String,
    pub session: String,
    pub gpu: String,
    /// "ogg" or "flac".
    pub format: String,
    /// Stop the Colab VM after this much idle time.
    pub idle_stop: Duration,
    /// Holds `separate.py` and `requirements.txt`.
    pub script_dir: PathBuf,
    /// Output root: `<stems_dir>/<track_id>/{vocals,drums,inst}.<ext>`.
    pub stems_dir: PathBuf,
}

impl StemConfig {
    pub fn from_env(repo_root: &Path, data_dir: &Path) -> Self {
        let mut cfg = Self::from_lookup(repo_root, data_dir, |key| std::env::var(key).ok());
        if std::env::var_os("DJ_STEM_BACKEND").is_none()
            && !Path::new(&colab_program(&cfg.colab_bin)).is_file()
            && !std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(&cfg.colab_bin).is_file()))
        {
            cfg.backend = StemBackend::Offline;
            cfg.format = "flac".into();
        }
        cfg
    }

    fn from_lookup(repo_root: &Path, data_dir: &Path, get: impl Fn(&str) -> Option<String>) -> Self {
        let get = |key: &str| get(key).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let backend = match get("DJ_STEM_BACKEND").map(|v| v.to_lowercase()).as_deref() {
            None | Some("colab") => StemBackend::Colab,
            Some("local") => StemBackend::Local,
            Some(other) => {
                tracing::warn!("DJ_STEM_BACKEND={other} is unknown, using colab");
                StemBackend::Colab
            }
        };
        let format = match get("DJ_STEM_FORMAT").map(|v| v.to_lowercase()) {
            None => "ogg".to_string(),
            Some(f) if FORMATS.contains(&f.as_str()) => f,
            Some(other) => {
                tracing::warn!("DJ_STEM_FORMAT={other} is unknown, using ogg");
                "ogg".to_string()
            }
        };
        let idle_minutes = get("DJ_COLAB_IDLE_MINUTES").and_then(|v| v.parse::<f64>().ok());
        let idle_stop = idle_minutes
            .and_then(|m| Duration::try_from_secs_f64(m * 60.0).ok())
            .unwrap_or(Duration::from_secs(15 * 60));
        Self {
            backend,
            colab_bin: get("DJ_COLAB_BIN").unwrap_or_else(|| "colab".into()),
            session: get("DJ_COLAB_SESSION").unwrap_or_else(|| "djagent-stems".into()),
            gpu: get("DJ_COLAB_GPU").unwrap_or_else(|| "T4".into()),
            format,
            idle_stop,
            script_dir: repo_root.join("stems"),
            stems_dir: data_dir.join("stems"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StemPaths {
    pub vocals: PathBuf,
    pub drums: PathBuf,
    pub inst: PathBuf,
}

impl StemPaths {
    fn in_dir(dir: &Path, ext: &str) -> Self {
        let path = |stem: &str| dir.join(format!("{stem}.{ext}"));
        Self { vocals: path("vocals"), drums: path("drums"), inst: path("inst") }
    }

    fn complete(&self) -> bool {
        [&self.vocals, &self.drums, &self.inst].into_iter().all(|p| file_size(p).is_some_and(|n| n > 0))
    }
}

/// Stems already on disk for a track (all three present).
pub fn existing_stems(stems_dir: &Path, track_id: &str) -> Option<StemPaths> {
    check_track_id(track_id).ok()?;
    let dir = stems_dir.join(track_id);
    FORMATS.iter().map(|ext| StemPaths::in_dir(&dir, ext)).find(StemPaths::complete)
}

#[derive(Default)]
struct SessionState {
    /// A Colab VM is (as far as we know) running and being billed.
    active: bool,
    /// Endpoint of the VM that has audio-separator installed.
    ready_endpoint: Option<String>,
    last_used: Option<Instant>,
    last_checked: Option<Instant>,
    cli_version: Option<String>,
}

pub struct StemService {
    cfg: StemConfig,
    state: Mutex<SessionState>,
    /// Held by whoever uses the VM: one job at a time.
    vm: tokio::sync::Mutex<()>,
    /// Bumped by `stop_session`; cancels running and waiting jobs.
    stops: watch::Sender<u64>,
}

impl StemService {
    pub fn new(cfg: StemConfig) -> Arc<Self> {
        Arc::new(Self {
            cfg,
            state: Mutex::default(),
            vm: tokio::sync::Mutex::new(()),
            stops: watch::channel(0).0,
        })
    }

    /// Separate one track, replacing stems it may already have. Jobs run one at a time.
    pub async fn separate(
        &self,
        track_id: &str,
        input: &Path,
        progress: Arc<dyn Fn(String, f32) + Send + Sync>,
    ) -> Result<StemPaths> {
        check_track_id(track_id)?;
        if !input.is_file() {
            bail!("Track file not found: {}", input.display());
        }
        let progress = Progress::new(progress);
        let cancel = Cancel::new(&self.stops);

        let _vm = match self.vm.try_lock() {
            Ok(guard) => guard,
            Err(_) => {
                progress.report("Waiting for the previous track…", 0.0);
                tokio::select! {
                    guard = self.vm.lock() => guard,
                    _ = cancel.cancelled() => bail!(STOPPED),
                }
            }
        };

        // Removed again on every way out, including when this future is dropped.
        let staging = Staging::create(&self.cfg.stems_dir, track_id)?;
        match self.cfg.backend {
            StemBackend::Offline | StemBackend::Local => self.separate_local(input, &staging.0, &cancel, &progress).await?,
            StemBackend::Colab => {
                // Keeps the watchdog's clock right even if the job fails or is dropped.
                let _touch = Touch(&self.state);
                if let Err(err) = self.separate_colab(track_id, input, &staging.0, &cancel, &progress).await {
                    if !is_kind(&err, FailKind::SessionLost) {
                        return Err(err);
                    }
                    tracing::warn!("Colab session was lost, retrying with a new one: {err:#}");
                    self.forget_session();
                    progress.report("Colab session was lost, starting a new one…", 0.0);
                    self.separate_colab(track_id, input, &staging.0, &cancel, &progress).await?;
                }
            }
        }
        let paths = install_stems(&staging.0, &self.cfg.stems_dir.join(track_id), &self.cfg.format)?;
        progress.report("Stems ready", 1.0);
        Ok(paths)
    }

    /// Cheap enough to poll: the CLI version is cached and the session is checked at most every 30 s.
    pub async fn info(&self) -> StemBackendInfo {
        let local = self.cfg.backend != StemBackend::Colab;
        if self.cfg.backend == StemBackend::Offline {
            return StemBackendInfo {
                colab_installed: false, colab_version: None, session: None,
                gpu: "local".into(), vocal_model: "htdemucs".into(), drum_model: "htdemucs".into(),
            };
        }
        let cached = self.state.lock().cli_version.clone();
        let colab_version = match cached {
            Some(v) => Some(v),
            None => {
                let version = self.colab(["version"], VERSION_TIMEOUT, None).await.ok().and_then(|out| parse_version(&out));
                self.state.lock().cli_version = version.clone();
                version
            }
        };
        if colab_version.is_some() && !local {
            let stale = self.state.lock().last_checked.is_none_or(|t| t.elapsed() > SESSION_CACHE);
            if stale {
                self.check_session().await;
            }
        }
        StemBackendInfo {
            colab_installed: colab_version.is_some(),
            colab_version,
            session: self.state.lock().active.then(|| self.cfg.session.clone()),
            gpu: if local { "local".into() } else { self.cfg.gpu.clone() },
            vocal_model: VOCAL_MODEL.into(),
            drum_model: DRUM_MODEL.into(),
        }
    }

    /// Stop the Colab VM now. Running and queued jobs fail with "session was stopped".
    pub async fn stop_session(&self) -> Result<()> {
        self.stops.send_modify(|n| *n += 1);
        let _vm = self.vm.lock().await;
        if self.cfg.backend != StemBackend::Colab {
            return Ok(());
        }
        self.stop_vm().await
    }

    /// Call once at startup (inside the tokio runtime). Also picks up a VM left over from an earlier run.
    pub fn spawn_idle_watchdog(self: &Arc<Self>) {
        if self.cfg.backend != StemBackend::Colab {
            return;
        }
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            if let Some(service) = weak.upgrade() {
                service.check_session().await;
            }
            loop {
                tokio::time::sleep(WATCHDOG_TICK).await;
                let Some(service) = weak.upgrade() else { return };
                service.stop_if_idle().await;
            }
        });
    }

    async fn stop_if_idle(&self) {
        let Ok(_vm) = self.vm.try_lock() else { return };
        let idle = {
            let s = self.state.lock();
            s.active && s.last_used.is_some_and(|t| t.elapsed() >= self.cfg.idle_stop)
        };
        if idle {
            tracing::info!("Stopping idle Colab session {}", self.cfg.session);
            if let Err(err) = self.stop_vm().await {
                tracing::warn!("Could not stop the idle Colab session, will retry: {err:#}");
            }
        }
    }

    /// Caller holds `vm`.
    async fn stop_vm(&self) -> Result<()> {
        match self.colab(["stop", "-s", &self.cfg.session], STATUS_TIMEOUT, None).await {
            Err(err) if err.kind != FailKind::SessionLost => return Err(err.into()),
            _ => self.forget_session(),
        }
        Ok(())
    }

    /// Refresh `active` from `colab status`. Skipped while a job runs, which knows better.
    async fn check_session(&self) {
        let Ok(_vm) = self.vm.try_lock() else { return };
        let status = self.colab(["status", "-s", &self.cfg.session], VERSION_TIMEOUT, None).await;
        let mut s = self.state.lock();
        s.last_checked = Some(Instant::now());
        match status {
            Ok(_) => {
                s.active = true;
                s.last_used.get_or_insert_with(Instant::now);
            }
            Err(err) if err.kind == FailKind::SessionLost => {
                s.active = false;
                s.ready_endpoint = None;
            }
            // Offline or signed out: keep what we know, so a running VM still gets stopped later.
            Err(err) => tracing::debug!("colab status failed: {err}"),
        }
    }

    fn forget_session(&self) {
        let mut s = self.state.lock();
        s.active = false;
        s.ready_endpoint = None;
        s.last_used = None;
        s.last_checked = Some(Instant::now());
    }

    // ------------------------------------------------------------ Colab job

    async fn separate_colab(
        &self,
        track_id: &str,
        input: &Path,
        staging: &Path,
        cancel: &Cancel,
        progress: &Progress,
    ) -> Result<()> {
        // Read first: a broken checkout should not start a VM.
        let script = self.read_script()?;
        self.ensure_session(staging, cancel, progress).await?;

        let remote_in = format!("{REMOTE_ROOT}/in/{track_id}.{}", safe_extension(input));
        let remote_out = format!("{REMOTE_ROOT}/out/{track_id}");
        let result = async {
            progress.report("Uploading track…", 0.12);
            self.transfer("upload", input.as_os_str(), remote_in.as_ref(), cancel).await?;

            let job = serde_json::json!({
                "input": remote_in,
                "out_dir": remote_out,
                "format": self.cfg.format,
                "model_dir": format!("{REMOTE_ROOT}/models"),
            });
            progress.report("Starting separation…", 0.18);
            self.run_script(&format!("JOB = {job}\n{script}"), staging, cancel, progress).await?;

            progress.report("Downloading stems…", 0.88);
            self.download_stems(&remote_out, staging, cancel, progress).await
        }
        .await;

        let gone = result.as_ref().is_err_and(|e| is_kind(e, FailKind::SessionLost) || is_kind(e, FailKind::Stopped));
        if !gone {
            let cleanup = format!(
                "import os, shutil\nshutil.rmtree({out}, ignore_errors=True)\nif os.path.exists({inp}): os.remove({inp})\n",
                out = py_str(&remote_out),
                inp = py_str(&remote_in),
            );
            if let Err(err) = self.snippet(&cleanup, staging, cancel).await {
                tracing::warn!("Could not clean up files on the Colab VM: {err}");
            }
        }
        result
    }

    /// Start or reuse the VM and make sure audio-separator is installed on it.
    async fn ensure_session(&self, staging: &Path, cancel: &Cancel, progress: &Progress) -> Result<()> {
        let session = self.cfg.session.as_str();
        progress.report("Connecting to Colab…", 0.01);
        let mut status = self.colab(["status", "-s", session], STATUS_TIMEOUT, Some(cancel)).await;
        if status.as_ref().is_err_and(|e| e.kind == FailKind::SessionLost) {
            self.forget_session();
            progress.report(&format!("Starting Colab GPU ({})…", self.cfg.gpu), 0.02);
            // Not cancellable: killing the CLI here could leave a VM running that nobody knows about.
            self.colab(["new", "-s", session, "--gpu", &self.cfg.gpu], NEW_TIMEOUT, None)
                .await
                .context("Could not start a Colab GPU")?;
            self.state.lock().active = true;
            status = self.colab(["status", "-s", session], STATUS_TIMEOUT, Some(cancel)).await;
        }
        let endpoint = parse_endpoint(&status?);
        {
            let mut s = self.state.lock();
            s.active = true;
            s.last_used = Some(Instant::now());
            if endpoint.is_some() && s.ready_endpoint == endpoint {
                return Ok(());
            }
        }

        // In a subprocess, so a failed import leaves nothing behind in the kernel.
        let probe = format!(
            "import os, subprocess, sys\n\
             for d in ('in', 'out', 'models'): os.makedirs('{REMOTE_ROOT}/' + d, exist_ok=True)\n\
             r = subprocess.run([sys.executable, '-c', 'import audio_separator, onnxruntime, soundfile, soxr'], capture_output=True, text=True)\n\
             print('{READY_MARKER}' if r.returncode == 0 else '{MISSING_MARKER} ' + r.stderr.strip()[-300:])\n"
        );
        progress.report("Checking the Colab VM…", 0.05);
        if !self.snippet(&probe, staging, cancel).await?.contains(READY_MARKER) {
            progress.report("Installing audio-separator…", 0.06);
            let requirements = self.cfg.script_dir.join("requirements.txt");
            let args = [OsStr::new("install"), "-s".as_ref(), session.as_ref(), "-r".as_ref(), requirements.as_os_str()];
            let installed = self.colab(args, INSTALL_TIMEOUT, Some(cancel)).await?;
            // `colab install` exits 0 even when pip fails, so ask again.
            let check = self.snippet(&probe, staging, cancel).await?;
            if !check.contains(READY_MARKER) {
                tracing::error!("colab install output:\n{}\nimport check:\n{}", redact(&installed), redact(&check));
                bail!("Could not install audio-separator on Colab: {}", summarize(&check, ""));
            }
        }
        self.state.lock().ready_endpoint = endpoint;
        Ok(())
    }

    async fn run_script(&self, code: &str, staging: &Path, cancel: &Cancel, progress: &Progress) -> Result<()> {
        let file = write_temp(staging, "job.py", code)?;
        let silence = EXEC_SILENCE_SECS.to_string();
        let args = [
            OsStr::new("exec"),
            "-s".as_ref(),
            self.cfg.session.as_ref(),
            "--timeout".as_ref(),
            silence.as_ref(),
            "-f".as_ref(),
            file.as_os_str(),
        ];
        let mut done = false;
        let result = self
            .colab_lines(args, EXEC_TIMEOUT, Some(cancel), &mut |line| {
                done |= report_stage(line, progress, 0.18, 0.87);
            })
            .await;
        if let Err(err) = result {
            if err.kind == FailKind::Timeout {
                // The kernel is still busy with this job and would block the next one.
                let _ = self.colab(["restart-kernel", "-s", &self.cfg.session], STATUS_TIMEOUT, None).await;
            }
            return Err(anyhow::Error::new(err).context("Separation failed"));
        }
        if !done {
            bail!("Separation failed: the script on Colab ended early");
        }
        Ok(())
    }

    async fn download_stems(&self, remote_out: &str, staging: &Path, cancel: &Cancel, progress: &Progress) -> Result<()> {
        let local = staging.join(MANIFEST);
        self.transfer("download", format!("{remote_out}/{MANIFEST}").as_ref(), local.as_os_str(), cancel).await?;
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&local)?).context("Unreadable stems.json from Colab")?;
        for (i, stem) in STEMS.iter().enumerate() {
            let name = format!("{stem}.{}", self.cfg.format);
            let local = staging.join(&name);
            self.transfer("download", format!("{remote_out}/{name}").as_ref(), local.as_os_str(), cancel).await?;
            let (got, expected) = (file_size(&local), manifest["stems"][stem]["bytes"].as_u64());
            if expected.is_none() || got != expected {
                bail!("Download of the {stem} stem is incomplete ({got:?} of {expected:?} bytes)");
            }
            progress.report("Downloading stems…", 0.90 + 0.03 * i as f32);
        }
        Ok(())
    }

    /// `colab upload|download`, with one retry for network hiccups.
    async fn transfer(&self, verb: &str, from: &OsStr, to: &OsStr, cancel: &Cancel) -> Result<()> {
        let args = [OsStr::new(verb), "-s".as_ref(), self.cfg.session.as_ref(), from, to];
        let mut result = self.colab(args, TRANSFER_TIMEOUT, Some(cancel)).await;
        if result.as_ref().is_err_and(|e| e.kind == FailKind::Other) {
            result = self.colab(args, TRANSFER_TIMEOUT, Some(cancel)).await;
        }
        result.with_context(|| format!("Colab {verb} failed"))?;
        Ok(())
    }

    /// Run a few lines of Python on the VM and return their stdout.
    async fn snippet(&self, code: &str, staging: &Path, cancel: &Cancel) -> Result<String> {
        let file = write_temp(staging, "snippet.py", code)?;
        let args = [
            OsStr::new("exec"),
            "-s".as_ref(),
            self.cfg.session.as_ref(),
            "--timeout".as_ref(),
            "120".as_ref(),
            "-f".as_ref(),
            file.as_os_str(),
        ];
        Ok(self.colab(args, SNIPPET_TIMEOUT, Some(cancel)).await?)
    }

    async fn colab<S: AsRef<OsStr>>(
        &self,
        args: impl IntoIterator<Item = S>,
        timeout: Duration,
        cancel: Option<&Cancel>,
    ) -> Result<String, CliError> {
        self.colab_lines(args, timeout, cancel, &mut |_| {}).await
    }

    async fn colab_lines<S: AsRef<OsStr>>(
        &self,
        args: impl IntoIterator<Item = S>,
        timeout: Duration,
        cancel: Option<&Cancel>,
        on_line: &mut (dyn FnMut(&str) + Send),
    ) -> Result<String, CliError> {
        let mut cmd = Command::new(colab_program(&self.cfg.colab_bin));
        cmd.args(args);
        run_process(cmd, timeout, cancel, on_line).await.map_err(|mut err| {
            if err.not_found {
                err.message = format!(
                    "Colab CLI `{}` not found. Install it with `uv tool install google-colab-cli` or set DJ_COLAB_BIN.",
                    self.cfg.colab_bin
                );
            }
            err
        })
    }

    // ------------------------------------------------------------ local job

    fn read_script(&self) -> Result<String> {
        let path = self.cfg.script_dir.join("separate.py");
        std::fs::read_to_string(&path).with_context(|| format!("Could not read {}", path.display()))
    }

    async fn separate_local(&self, input: &Path, staging: &Path, cancel: &Cancel, progress: &Progress) -> Result<()> {
        let offline = self.cfg.backend == StemBackend::Offline;
        let mut cmd = match std::env::var_os("DJ_STEM_PYTHON").filter(|v| !v.is_empty()) {
            Some(python) => Command::new(python),
            None => {
                let mut uv = Command::new("uv");
                uv.args(["run", "--no-project", "--python", "3.12", "--with-requirements"])
                    .arg(self.cfg.script_dir.join(if offline { "requirements-local.txt" } else { "requirements.txt" }))
                    .arg("python");
                uv
            }
        };
        cmd.arg(self.cfg.script_dir.join(if offline { "local.py" } else { "separate.py" }))
            .arg("--input")
            .arg(input)
            .arg("--out-dir")
            .arg(staging)
            .args(["--format", &self.cfg.format]);
        if !offline {
            cmd.arg("--model-dir").arg(self.cfg.stems_dir.parent().unwrap_or(&self.cfg.stems_dir).join("models"));
        }
        progress.report("Starting local separation…", 0.01);
        let mut done = false;
        run_process(cmd, LOCAL_TIMEOUT, Some(cancel), &mut |line| done |= report_stage(line, progress, 0.02, 0.98))
            .await
            .context("Local separation failed")?;
        if !done {
            bail!("Local separation failed: the script ended early");
        }
        Ok(())
    }
}

// -------------------------------------------------------------------- errors

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailKind {
    /// Not signed in to Google.
    Auth,
    /// The VM is gone (or was never started).
    SessionLost,
    Timeout,
    /// `stop_session` was called.
    Stopped,
    Other,
}

#[derive(Debug)]
struct CliError {
    kind: FailKind,
    message: String,
    not_found: bool,
}

impl CliError {
    fn new(kind: FailKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into(), not_found: false }
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CliError {}

fn is_kind(err: &anyhow::Error, kind: FailKind) -> bool {
    err.downcast_ref::<CliError>().is_some_and(|e| e.kind == kind)
}

/// Turn the output of a failed command into something a person can act on.
fn classify(stdout: &str, stderr: &str) -> CliError {
    let all = format!("{stdout}\n{stderr}");
    let has = |needles: &[&str]| needles.iter().any(|n| all.contains(n));
    if has(&["appears to be lost (404/401)"])
        || all.lines().any(|l| l.contains("[colab] Session '") && l.contains("' not found."))
    {
        return CliError::new(FailKind::SessionLost, "The Colab session is not running.");
    }
    if has(&[
        "To authorize colab-cli",
        "Enter the authorization code",
        "No valid default credentials found",
        "invalid_grant",
        "insufficient authentication scopes",
    ]) || all.lines().any(|l| {
        l.contains("Failed to issue request") && (l.contains(": Unauthorized") || l.contains(": Forbidden"))
    }) {
        let mut message = SIGN_IN_HELP.to_string();
        if has(&["Could not read the OAuth token from the OS keyring"]) {
            message.push_str(" (The saved login could not be read: unlock the system keyring first.)");
        }
        return CliError::new(FailKind::Auth, message);
    }
    CliError::new(FailKind::Other, summarize(stdout, stderr))
}

/// Last meaningful line of the output, which is where Python and the CLI put the reason.
fn summarize(stdout: &str, stderr: &str) -> String {
    let last = |text: &str| {
        strip_ansi(text)
            .lines()
            .map(|l| l.trim_matches(|c: char| c.is_whitespace() || "│╭╮╰╯─".contains(c)))
            .rfind(|l| l.chars().any(char::is_alphanumeric) && !l.starts_with("STAGE "))
            .map(|l| redact(l.strip_prefix("[colab] ").unwrap_or(l)))
    };
    let line = last(stderr).or_else(|| last(stdout)).unwrap_or_else(|| "no output".into());
    match line.char_indices().nth(300) {
        Some((i, _)) => format!("{}…", &line[..i]),
        None => line,
    }
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
        } else if chars.peek() == Some(&'[') {
            chars.next();
            // Parameters, then one final letter.
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        }
    }
    out
}

/// CLI errors can quote request URLs that carry the VM's access token.
fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("token=") {
        let value = at + "token=".len();
        out.push_str(&rest[..value]);
        out.push_str("REDACTED");
        rest = rest[value..].trim_start_matches(|c: char| !c.is_whitespace() && !"&'\")".contains(c));
    }
    out + rest
}

// -------------------------------------------------------------------- processes

#[derive(Clone)]
struct Cancel {
    stops: watch::Receiver<u64>,
    start: u64,
}

impl Cancel {
    fn new(stops: &watch::Sender<u64>) -> Self {
        let stops = stops.subscribe();
        let start = *stops.borrow();
        Self { stops, start }
    }

    async fn cancelled(&self) {
        let mut stops = self.stops.clone();
        let closed = stops.wait_for(|n| *n != self.start).await.is_err();
        if closed {
            std::future::pending::<()>().await;
        }
    }
}

/// Run a command to completion and return (the tail of) its stdout. Stdin is closed, so a CLI that
/// wants an interactive login fails right away instead of waiting forever.
async fn run_process(
    mut cmd: Command,
    timeout: Duration,
    cancel: Option<&Cancel>,
    on_line: &mut (dyn FnMut(&str) + Send),
) -> Result<String, CliError> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("NO_COLOR", "1")
        .env("PYTHONUNBUFFERED", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUTF8", "1")
        .kill_on_drop(true);
    let name = describe(&cmd);
    tracing::debug!("running {name}");
    let mut child = cmd.spawn().map_err(|err| CliError {
        kind: FailKind::Other,
        message: format!("Could not run {name}: {err}"),
        not_found: err.kind() == std::io::ErrorKind::NotFound,
    })?;
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());

    let work = async {
        let mut ignore = |_: &str| {};
        let (out, err) = tokio::join!(read_lines(stdout, on_line), read_lines(stderr, &mut ignore));
        (child.wait().await, out, err)
    };
    let cancelled = async {
        match cancel {
            Some(c) => c.cancelled().await,
            None => std::future::pending().await,
        }
    };
    let (status, out, err) = tokio::select! {
        biased;
        _ = cancelled => return Err(CliError::new(FailKind::Stopped, STOPPED)),
        result = tokio::time::timeout(timeout, work) => result.map_err(|_| {
            tracing::error!("{name} timed out after {timeout:?}");
            CliError::new(FailKind::Timeout, format!("`{name}` did not finish within {} s", timeout.as_secs()))
        })?,
    };
    let status = status.map_err(|e| CliError::new(FailKind::Other, format!("{name}: {e}")))?;
    if status.success() {
        return Ok(out);
    }
    let failure = classify(&out, &err);
    // A missing session is an everyday answer to `colab status`, not a problem.
    if failure.kind != FailKind::SessionLost {
        tracing::error!("{name} failed ({status})\nstderr:\n{}\nstdout:\n{}", redact(&err), redact(&out));
    }
    Err(failure)
}

/// Program and subcommand, for messages.
fn describe(cmd: &Command) -> String {
    let cmd = cmd.as_std();
    let program = Path::new(cmd.get_program()).file_name().unwrap_or(cmd.get_program());
    let sub = cmd.get_args().next().unwrap_or_default();
    format!("{} {}", program.to_string_lossy(), sub.to_string_lossy())
}

/// Feed lines (split on \n or \r) to `on_line` and return the last `OUTPUT_TAIL` bytes.
async fn read_lines(pipe: Option<impl AsyncRead + Unpin>, on_line: &mut (dyn FnMut(&str) + Send)) -> String {
    let Some(mut pipe) = pipe else { return String::new() };
    let mut tail: Vec<u8> = Vec::new();
    let mut line: Vec<u8> = Vec::new();
    let mut buf = [0u8; 8192];
    while let Ok(n) = pipe.read(&mut buf).await {
        if n == 0 {
            break;
        }
        for &b in &buf[..n] {
            if b == b'\n' || b == b'\r' {
                on_line(&String::from_utf8_lossy(&line));
                line.clear();
            } else if line.len() < OUTPUT_TAIL {
                line.push(b);
            }
        }
        tail.extend_from_slice(&buf[..n]);
        if tail.len() > 2 * OUTPUT_TAIL {
            tail.drain(..tail.len() - OUTPUT_TAIL);
        }
    }
    if !line.is_empty() {
        on_line(&String::from_utf8_lossy(&line));
    }
    String::from_utf8_lossy(&tail).into_owned()
}

/// `uv tool install` puts the CLI in ~/.local/bin, which a server's PATH may lack.
fn colab_program(bin: &str) -> OsString {
    if !bin.contains('/') {
        let in_path = std::env::var_os("PATH")
            .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(bin).is_file()));
        if !in_path {
            if let Some(home) = std::env::var_os("HOME") {
                let fallback = Path::new(&home).join(".local/bin").join(bin);
                if fallback.is_file() {
                    return fallback.into();
                }
            }
        }
    }
    bin.into()
}

// -------------------------------------------------------------------- progress

/// Never lets the fraction go backwards (retries, repeated lines).
struct Progress {
    report: ProgressFn,
    max: Mutex<f32>,
}

impl Progress {
    fn new(report: ProgressFn) -> Self {
        Self { report, max: Mutex::new(0.0) }
    }

    fn report(&self, text: &str, fraction: f32) {
        let fraction = {
            let mut max = self.max.lock();
            *max = max.max(fraction.clamp(0.0, 1.0));
            *max
        };
        (self.report)(text.to_string(), fraction);
    }
}

/// `STAGE <name> <fraction>` as printed by separate.py.
fn parse_stage(line: &str) -> Option<(&str, f32)> {
    let mut words = line.trim().strip_prefix("STAGE ")?.split_whitespace();
    let (name, fraction) = (words.next()?, words.next()?.parse::<f32>().ok()?);
    (words.next().is_none() && fraction.is_finite()).then_some((name, fraction.clamp(0.0, 1.0)))
}

fn stage_text(name: &str) -> &'static str {
    match name {
        "decode" => "Preparing audio…",
        "load_vocal_model" => "Loading the vocal model…",
        "vocal_pass" => "Separating vocals…",
        "load_drum_model" => "Loading the drum model…",
        "drum_pass" => "Separating drums…",
        "mixdown" => "Mixing stems…",
        _ => "Separating stems…",
    }
}

/// Map a STAGE line into `from..to` of the whole job. Returns true for `STAGE done`.
fn report_stage(line: &str, progress: &Progress, from: f32, to: f32) -> bool {
    let Some((name, fraction)) = parse_stage(line) else { return false };
    if name == "done" {
        return true;
    }
    progress.report(stage_text(name), from + (to - from) * fraction);
    false
}

// -------------------------------------------------------------------- files and parsing

/// Hidden working directory next to the finished stems, deleted on drop.
struct Staging(PathBuf);

impl Staging {
    fn create(stems_dir: &Path, track_id: &str) -> Result<Self> {
        let dir = stems_dir.join(format!(".tmp-{track_id}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
        Ok(Self(dir))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Touch<'a>(&'a Mutex<SessionState>);

impl Drop for Touch<'_> {
    fn drop(&mut self) {
        self.0.lock().last_used = Some(Instant::now());
    }
}

/// Move a complete set of stems into place. Partial sets never get this far.
fn install_stems(staging: &Path, dest: &Path, format: &str) -> Result<StemPaths> {
    if !StemPaths::in_dir(staging, format).complete() {
        bail!("Separation finished without producing all three stems");
    }
    std::fs::create_dir_all(dest)?;
    let names = STEMS.iter().map(|stem| format!("{stem}.{format}")).chain([MANIFEST.to_string()]);
    for name in names {
        std::fs::rename(staging.join(&name), dest.join(&name)).with_context(|| format!("store {name}"))?;
    }
    for other in FORMATS.iter().filter(|f| **f != format) {
        for stem in STEMS {
            let _ = std::fs::remove_file(dest.join(format!("{stem}.{other}")));
        }
    }
    Ok(StemPaths::in_dir(dest, format))
}

/// Ids become directory names here and on the VM.
fn check_track_id(id: &str) -> Result<()> {
    let ok = !id.is_empty() && !id.starts_with('.') && !id.chars().any(|c| c == '/' || c == '\\' || c.is_control());
    ok.then_some(()).ok_or_else(|| anyhow!("Invalid track id {id:?}"))
}

fn safe_extension(path: &Path) -> String {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !ext.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric()) {
        ext
    } else {
        "bin".into()
    }
}

/// JSON string literals are valid Python string literals.
fn py_str(s: &str) -> String {
    serde_json::Value::from(s).to_string()
}

fn write_temp(dir: &Path, name: &str, content: &str) -> Result<PathBuf> {
    let path = dir.join(name);
    std::fs::write(&path, content).with_context(|| format!("write {}", path.display()))?;
    Ok(path)
}

fn file_size(path: &Path) -> Option<u64> {
    std::fs::metadata(path).ok().filter(|m| m.is_file()).map(|m| m.len())
}

/// "Version: 0.8.1" -> "0.8.1"
fn parse_version(out: &str) -> Option<String> {
    out.lines().find_map(|l| l.trim().strip_prefix("Version:")).map(|v| v.trim().to_string())
}

/// "[name] endpoint | Hardware: T4 | ..." -> "endpoint"
fn parse_endpoint(out: &str) -> Option<String> {
    let line = out.lines().find(|l| l.starts_with('[') && l.contains("| Hardware:"))?;
    let (_, rest) = line.split_once("] ")?;
    Some(rest.split('|').next()?.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("djagent-stems-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn stage_lines() {
        assert_eq!(parse_stage("STAGE vocal_pass 0.2"), Some(("vocal_pass", 0.2)));
        assert_eq!(parse_stage("  STAGE done 1.0\r"), Some(("done", 1.0)));
        assert_eq!(parse_stage("STAGE drum_pass 7"), Some(("drum_pass", 1.0)));
        for bad in ["", "STAGE", "STAGE x", "STAGE x y", "STAGE x NaN", "STAGE x 0.1 y", "stage x 0.1", "a STAGE x 0.1"] {
            assert_eq!(parse_stage(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn progress_is_monotonic_and_mapped() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        let progress = Progress::new(Arc::new(move |t, f| sink.lock().push((t, f))));
        assert!(!report_stage("STAGE vocal_pass 0.5", &progress, 0.2, 0.8));
        assert!(!report_stage("STAGE decode 0.1", &progress, 0.2, 0.8));
        assert!(!report_stage("noise", &progress, 0.2, 0.8));
        assert!(report_stage("STAGE done 1.0", &progress, 0.2, 0.8));
        let seen = seen.lock();
        assert_eq!(seen[..], [("Separating vocals…".into(), 0.5), ("Preparing audio…".into(), 0.5)]);
    }

    #[test]
    fn existing_stems_needs_all_three() {
        let root = temp_dir("existing");
        let dir = root.join("t1");
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(existing_stems(&root, "t1"), None);
        std::fs::write(dir.join("vocals.ogg"), "x").unwrap();
        std::fs::write(dir.join("drums.ogg"), "x").unwrap();
        std::fs::write(dir.join("inst.flac"), "x").unwrap();
        assert_eq!(existing_stems(&root, "t1"), None);
        std::fs::write(dir.join("inst.ogg"), "").unwrap();
        assert_eq!(existing_stems(&root, "t1"), None, "empty files do not count");
        std::fs::write(dir.join("inst.ogg"), "x").unwrap();
        assert_eq!(existing_stems(&root, "t1"), Some(StemPaths::in_dir(&dir, "ogg")));
        for bad in ["", "..", "../t1", "a/b", ".tmp-t1"] {
            assert_eq!(existing_stems(&root, bad), None);
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn config_from_env() {
        let load = |vars: &[(&str, &str)]| {
            let vars: Vec<(String, String)> = vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            StemConfig::from_lookup(Path::new("/repo"), Path::new("/data"), move |key| {
                vars.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
            })
        };
        let c = load(&[]);
        assert_eq!((c.backend, c.colab_bin.as_str(), c.session.as_str()), (StemBackend::Colab, "colab", "djagent-stems"));
        assert_eq!((c.gpu.as_str(), c.format.as_str(), c.idle_stop.as_secs()), ("T4", "ogg", 900));
        assert_eq!((c.script_dir, c.stems_dir), (PathBuf::from("/repo/stems"), PathBuf::from("/data/stems")));

        let c = load(&[
            ("DJ_STEM_BACKEND", "Local"),
            ("DJ_COLAB_BIN", "/x/colab"),
            ("DJ_COLAB_SESSION", "s"),
            ("DJ_COLAB_GPU", "L4"),
            ("DJ_STEM_FORMAT", "FLAC"),
            ("DJ_COLAB_IDLE_MINUTES", "0.5"),
        ]);
        assert_eq!((c.backend, c.colab_bin.as_str(), c.session.as_str()), (StemBackend::Local, "/x/colab", "s"));
        assert_eq!((c.gpu.as_str(), c.format.as_str(), c.idle_stop.as_secs()), ("L4", "flac", 30));

        let c = load(&[("DJ_STEM_FORMAT", "mp3"), ("DJ_COLAB_IDLE_MINUTES", "-3"), ("DJ_COLAB_GPU", " ")]);
        assert_eq!((c.gpu.as_str(), c.format.as_str(), c.idle_stop.as_secs()), ("T4", "ogg", 900));
    }

    #[test]
    fn cli_errors() {
        let auth = classify("", "\nTo authorize colab-cli, visit this URL in any browser:\n\n  https://x\n\nAborted.\n");
        assert_eq!(auth.kind, FailKind::Auth);
        assert!(auth.message.contains("colab sessions"));
        let unauthorized = classify("", "ColabRequestError: Failed to issue request GET https://x: Unauthorized");
        assert_eq!(unauthorized.kind, FailKind::Auth);
        assert_eq!(classify("", "[colab] Session 'a' not found.").kind, FailKind::SessionLost);
        assert_eq!(classify("[colab] Session 'a' appears to be lost (404/401). Cleaning up.", "").kind, FailKind::SessionLost);

        let quota = classify("[colab] Creating session 'a'...", "[colab] Backend rejected accelerator 'T4'.");
        assert_eq!((quota.kind, quota.message.as_str()), (FailKind::Other, "Backend rejected accelerator 'T4'."));
        let python = classify("STAGE decode 0.02", "Traceback\n\u{1b}[0;31mRuntimeError\u{1b}[0m: out of memory\n\n");
        assert_eq!(python.message, "RuntimeError: out of memory");
        let token = classify("[colab] Upload failed: 500 for url: https://x/a?authuser=0&colab-runtime-proxy-token=s3cr.et&b=1", "");
        assert!(!token.message.contains("s3cr") && token.message.ends_with("token=REDACTED&b=1"), "{}", token.message);
    }

    #[test]
    fn cli_output_parsing() {
        assert_eq!(parse_version("Version: 0.8.1\n").as_deref(), Some("0.8.1"));
        assert_eq!(parse_version("nope"), None);
        let status = "[colab] Pruned 1 stale local session(s).\n[s] gpu-t4-abc | Hardware: T4 | Shape: Standard | Variant: GPU | Status: IDLE\n";
        assert_eq!(parse_endpoint(status).as_deref(), Some("gpu-t4-abc"));
        assert_eq!(safe_extension(Path::new("/a/b.MP3")), "mp3");
        assert_eq!(safe_extension(Path::new("/a/b.m'p")), "bin");
        assert_eq!(py_str("a\"b"), r#""a\"b""#);
    }

    /// Whole jobs against a stand-in `colab` that keeps the "VM" in a local directory.
    #[cfg(unix)]
    mod fake_cli {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        const FAKE: &str = r#"#!/bin/sh
root=$(dirname "$0")
echo "$*" >> "$root/calls"
[ -e "$root/signed_out" ] && { echo "To authorize colab-cli, visit this URL in any browser:" >&2; echo Aborted. >&2; exit 1; }
cmd=$1; shift
need_vm() { [ -e "$root/vm" ] || { echo "[colab] Session 'fake' not found."; exit 1; }; }
case $cmd in
  version) echo "Version: 9.9.9" ;;
  status) need_vm; echo "[fake] endpoint-$(cat "$root/vm") | Hardware: T4 | Status: IDLE" ;;
  new) echo x >> "$root/boots"; wc -l < "$root/boots" | tr -d ' ' > "$root/vm"; rm -f "$root/installed" ;;
  stop) need_vm; rm "$root/vm" ;;
  install) need_vm; [ -e "$root/pip_broken" ] || touch "$root/installed" ;;
  upload) need_vm; [ -s "$3" ] && mkdir -p "$root$(dirname "$4")" && cp "$3" "$root$4" ;;
  download) need_vm; cp "$root$3" "$4" || { echo "[colab] Download failed: gone"; exit 1; } ;;
  exec)
    need_vm
    eval "file=\${$#}"
    if grep -q '^JOB = ' "$file"; then
      [ -e "$root/hang" ] && { touch "$root/hanging"; exec sleep 60; }
      [ -e "$root/lose_vm" ] && { rm "$root/lose_vm" "$root/vm"; echo "[colab] Session 'fake' appears to be lost (404/401). Cleaning up."; exit 1; }
      [ -e "$root/oom" ] && { echo "STAGE vocal_pass 0.2"; echo "RuntimeError: CUDA out of memory" >&2; exit 1; }
      out="$root$(sed -n 's/^JOB = .*"out_dir":"\([^"]*\)".*/\1/p' "$file")"
      mkdir -p "$out"
      echo "STAGE vocal_pass 0.2"; echo "STAGE drum_pass 0.6"
      for s in vocals drums inst; do printf "$s" > "$out/$s.ogg"; done
      echo '{"stems":{"vocals":{"bytes":6},"drums":{"bytes":5},"inst":{"bytes":4}}}' > "$out/stems.json"
      [ -e "$root/truncate" ] && printf v > "$out/vocals.ogg"
      echo "STAGE done 1.0"
    elif grep -q DJAGENT_READY "$file"; then
      [ -e "$root/installed" ] && echo DJAGENT_READY || echo "DJAGENT_MISSING ModuleNotFoundError: audio_separator"
    elif grep -q rmtree "$file"; then rm -rf "$root/content/djagent/in" "$root/content/djagent/out"
    fi ;;
esac
"#;

        struct Fixture {
            root: PathBuf,
            service: Arc<StemService>,
            input: PathBuf,
        }

        impl Fixture {
            fn new(name: &str) -> Self {
                let root = temp_dir(name);
                let bin = root.join("colab");
                // Written by a child process: a write handle inherited by another test's child
                // would make running the script fail with "text file busy".
                let copied = std::process::Command::new("sh")
                    .args(["-c", "printf %s \"$1\" > \"$2\"", "sh", FAKE])
                    .arg(&bin)
                    .status();
                assert!(copied.unwrap().success());
                std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
                std::fs::create_dir_all(root.join("repo/stems")).unwrap();
                std::fs::write(root.join("repo/stems/separate.py"), "print('hi')\n").unwrap();
                std::fs::write(root.join("repo/stems/requirements.txt"), "x\n").unwrap();
                let input = root.join("My song, it's \"loud\".MP3");
                std::fs::write(&input, "audio").unwrap();
                let mut cfg = StemConfig::from_lookup(&root.join("repo"), &root.join("data"), |_| None);
                cfg.colab_bin = bin.to_string_lossy().into_owned();
                cfg.session = "fake".into();
                Self { service: StemService::new(cfg), input, root }
            }

            fn set(&self, flag: &str) {
                std::fs::write(self.root.join(flag), "").unwrap();
            }

            fn calls(&self, prefix: &str) -> usize {
                let calls = std::fs::read_to_string(self.root.join("calls")).unwrap_or_default();
                calls.lines().filter(|l| l.starts_with(prefix)).count()
            }

            async fn run(&self, id: &str) -> Result<StemPaths> {
                self.service.separate(id, &self.input, Arc::new(|_, _| {})).await
            }

            fn leftovers(&self) -> usize {
                let entries = std::fs::read_dir(self.root.join("data/stems")).unwrap();
                entries.filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with('.')).count()
            }
        }

        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.root);
            }
        }

        #[tokio::test]
        async fn full_job_and_session_reuse() {
            let f = Fixture::new("full");
            let seen = Arc::new(Mutex::new(Vec::new()));
            let sink = seen.clone();
            let paths = f.service.separate("t1", &f.input, Arc::new(move |t, p| sink.lock().push((t, p)))).await.unwrap();
            assert_eq!(std::fs::read_to_string(&paths.inst).unwrap(), "inst");
            assert_eq!(existing_stems(&f.root.join("data/stems"), "t1"), Some(paths));
            assert!(f.root.join("data/stems/t1/stems.json").is_file());
            assert_eq!(f.leftovers(), 0);
            assert!(!f.root.join("content/djagent/in").exists(), "remote files are removed");
            {
                let seen = seen.lock();
                let texts: Vec<&str> = seen.iter().map(|(t, _)| t.as_str()).collect();
                for want in ["Starting Colab GPU (T4)…", "Installing audio-separator…", "Uploading track…",
                    "Separating vocals…", "Separating drums…", "Downloading stems…"] {
                    assert!(texts.contains(&want), "{want} missing from {texts:?}");
                }
                assert!(seen.windows(2).all(|w| w[0].1 <= w[1].1));
                assert_eq!(seen.last().unwrap().1, 1.0);
            }

            f.run("t2").await.unwrap();
            assert_eq!((f.calls("new"), f.calls("install")), (1, 1), "second job reuses the VM");

            let info = f.service.info().await;
            assert_eq!((info.colab_version.as_deref(), info.session.as_deref()), (Some("9.9.9"), Some("fake")));
            f.service.stop_session().await.unwrap();
            assert_eq!(f.service.info().await.session, None);
            f.service.stop_session().await.unwrap();
        }

        #[tokio::test]
        async fn errors_are_readable_and_leave_nothing_behind() {
            let f = Fixture::new("errors");
            f.set("signed_out");
            assert_eq!(format!("{:#}", f.run("t").await.unwrap_err()), SIGN_IN_HELP);
            std::fs::remove_file(f.root.join("signed_out")).unwrap();

            f.set("pip_broken");
            let err = format!("{:#}", f.run("t").await.unwrap_err());
            assert!(err.contains("install audio-separator") && err.contains("ModuleNotFoundError"), "{err}");
            std::fs::remove_file(f.root.join("pip_broken")).unwrap();

            f.set("oom");
            let err = format!("{:#}", f.run("t").await.unwrap_err());
            assert_eq!(err, "Separation failed: RuntimeError: CUDA out of memory");
            std::fs::remove_file(f.root.join("oom")).unwrap();

            f.set("truncate");
            let err = format!("{:#}", f.run("t").await.unwrap_err());
            assert!(err.contains("vocals stem is incomplete"), "{err}");

            assert_eq!(existing_stems(&f.root.join("data/stems"), "t"), None);
            assert_eq!(f.leftovers(), 0);
            assert!(f.run("../t").await.is_err());
        }

        #[tokio::test]
        async fn missing_cli() {
            let f = Fixture::new("missing");
            let mut cfg = f.service.cfg.clone();
            cfg.colab_bin = f.root.join("nope").to_string_lossy().into_owned();
            let service = StemService::new(cfg);
            let err = service.separate("t", &f.input, Arc::new(|_, _| {})).await.unwrap_err();
            assert!(format!("{err:#}").contains("uv tool install google-colab-cli"), "{err:#}");
            assert!(!service.info().await.colab_installed);
        }

        #[tokio::test]
        async fn lost_session_is_retried_once() {
            let f = Fixture::new("lost");
            f.set("lose_vm");
            f.run("t").await.unwrap();
            assert_eq!((f.calls("new"), f.calls("install")), (2, 2));
        }

        #[tokio::test]
        async fn stop_cancels_running_and_queued_jobs() {
            let f = Arc::new(Fixture::new("stop"));
            f.set("hang");
            let spawn = |id: &'static str| {
                let f = f.clone();
                tokio::spawn(async move { f.run(id).await })
            };
            let running = spawn("a");
            while !f.root.join("hanging").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let queued = spawn("b");
            tokio::time::sleep(Duration::from_millis(50)).await;
            let started = Instant::now();
            f.service.stop_session().await.unwrap();
            for job in [running, queued] {
                assert!(format!("{:#}", job.await.unwrap().unwrap_err()).contains(STOPPED));
            }
            assert!(started.elapsed() < Duration::from_secs(10));
            assert!(!f.root.join("vm").exists());
            assert_eq!((f.calls("new"), f.leftovers()), (1, 0));
        }

        #[tokio::test]
        async fn idle_vm_is_stopped() {
            let f = Fixture::new("idle");
            f.run("t").await.unwrap();
            f.service.stop_if_idle().await;
            assert_eq!(f.calls("stop"), 0);
            f.service.state.lock().last_used = Instant::now().checked_sub(Duration::from_secs(3600));
            f.service.stop_if_idle().await;
            assert_eq!(f.calls("stop"), 1);
            f.service.stop_if_idle().await;
            assert_eq!(f.calls("stop"), 1);
        }

        #[tokio::test]
        async fn leftover_vm_is_adopted() {
            let f = Fixture::new("adopt");
            std::fs::write(f.root.join("vm"), "7").unwrap();
            f.service.check_session().await;
            let state = f.service.state.lock();
            assert!(state.active && state.last_used.is_some());
        }
    }
}
