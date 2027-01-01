use crate::{i18n::t, model::{APP_NAME, CorePaths, app_data, exe_dir}};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, Command},
    sync::{Mutex as AsyncMutex, oneshot},
    task::JoinHandle,
    time::timeout,
};
use zeroize::Zeroizing;

const RPC_TIMEOUT: Duration = Duration::from_secs(5);

// Bound memory even if a broken daemon writes indefinitely without a newline.
// Allow large offline-cache inventories, while keeping diagnostics much smaller.
async fn core_line(
    reader: &mut (impl tokio::io::AsyncBufRead + Unpin),
    limit: u64,
) -> Option<String> {
    let mut line = Vec::new();
    let size = reader.take(limit + 1).read_until(b'\n', &mut line).await.ok()?;
    if size == 0 || size as u64 > limit || !line.ends_with(b"\n") {
        return None;
    }
    String::from_utf8(line).ok()
}

// Keep draining stderr even after a malformed diagnostic. Dropping this pipe
// could terminate the daemon on its next write. Never log fragments of a line.
async fn diagnostic_line(reader: &mut (impl tokio::io::AsyncBufRead + Unpin)) -> Option<String> {
    const LIMIT: u64 = 64 * 1024;
    let mut line = Vec::new();
    let size = reader.take(LIMIT + 1).read_until(b'\n', &mut line).await.ok()?;
    if size == 0 {
        return None;
    }
    if size as u64 > LIMIT {
        while !line.ends_with(b"\n") {
            line.clear();
            if reader.take(LIMIT).read_until(b'\n', &mut line).await.ok()? == 0 {
                break;
            }
        }
        return Some("Oversized diagnostic omitted".into());
    }
    Some(String::from_utf8(line).unwrap_or_else(|_| "Invalid UTF-8 diagnostic omitted".into()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoreError {
    Missing,
    Download,
    Integrity,
    Incompatible,
    Pipe,
    Timeout,
    Protocol,
    SignIn,
    SessionRefresh,
    SessionInUse,
    Setup,
    Unsupported,
    Busy,
    Network,
    RateLimited,
    ServerUnavailable,
    TrackUnavailable,
    AudioOutput,
    OfflineStorage,
    OfflineTooLarge,
    OfflineSource,
    Drm,
    Decode,
    Unavailable,
}

impl CoreError {
    pub fn from_code(code: &str) -> Self {
        match code {
            "signIn" => Self::SignIn,
            "sessionRefresh" => Self::SessionRefresh,
            "setup" => Self::Setup,
            "unsupported" => Self::Unsupported,
            "busy" => Self::Busy,
            "network" => Self::Network,
            "rateLimited" => Self::RateLimited,
            "serverUnavailable" => Self::ServerUnavailable,
            "trackUnavailable" => Self::TrackUnavailable,
            "audioOutput" => Self::AudioOutput,
            "offlineStorage" => Self::OfflineStorage,
            "offlineTooLarge" => Self::OfflineTooLarge,
            "offlineSource" => Self::OfflineSource,
            "drm" => Self::Drm,
            "decode" => Self::Decode,
            "invalid" => Self::Protocol,
            _ => Self::Unavailable,
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::Missing => t("Укажите путь к amcore.exe версии 0.2.0 в настройках."),
            Self::Download => {
                t("Не удалось загрузить Native Core с GitHub. Проверьте сеть или укажите путь к установленному ядру.")
            }
            Self::Integrity => t("Контрольная сумма Native Core не совпала. Установка остановлена."),
            Self::Incompatible => t("Требуется Native Core 0.2.0 с протоколом 1."),
            Self::Pipe => t("Связь с плеером прервана."),
            Self::Timeout => t("Плеер не ответил вовремя."),
            Self::Protocol => t("Ядро вернуло неожиданный ответ."),
            Self::SignIn => t("Войдите в Apple Music в настройках Juniper."),
            Self::SessionRefresh => {
                t("SDK не обновил сессию Apple Music. Войдите заново в настройках Juniper.")
            }
            Self::SessionInUse => {
                t("Сессия Apple Music занята. Подключимся, когда она освободится.")
            }
            Self::Setup => t("Проверьте папку runtime и содержимое нативного комплекта."),
            Self::Unsupported => {
                t("Выбранное качество или этот трек недоступны. Выберите другой вариант качества в настройках.")
            }
            Self::Busy => t("Ядро занято. Дождитесь завершения операции."),
            Self::Network => t("Не удалось загрузить трек. Проверьте подключение к интернету."),
            Self::RateLimited => t("Apple Music временно ограничил запросы. Попробуйте чуть позже."),
            Self::TrackUnavailable => t("Эта запись недоступна в каталоге Apple Music для вашего региона."),
            Self::ServerUnavailable => t("Сервер Apple Music временно недоступен. Попробуйте позже."),
            Self::AudioOutput => t("Не удалось вывести звук. Проверьте устройство воспроизведения."),
            Self::OfflineStorage => t("Не удалось сохранить трек. Проверьте свободное место и доступ к папке кэша."),
            Self::OfflineTooLarge => t("Трек превышает лимит оффлайн-кэша. Увеличьте лимит в настройках воспроизведения."),
            Self::OfflineSource => t("Не удалось получить аудио для скачивания. Проверьте доступность трека и выбранное качество."),
            Self::Drm => t("Не удалось расшифровать трек (DRM). Проверьте подписку или перезапустите плеер."),
            Self::Decode => t("Не удалось декодировать аудиопоток этого трека."),
            Self::Unavailable => {
                t("Ядро не смогло воспроизвести трек. Проверьте соединение, подписку и доступность выбранного качества.")
            }
        }
    }

    pub fn connection_lost(self) -> bool {
        matches!(self, Self::Pipe | Self::Timeout | Self::Protocol)
    }
}

#[derive(Deserialize)]
pub struct Hello {
    pub protocol: u32,
    pub version: String,
    pub formats: Vec<String>,
    #[serde(default, rename = "embeddedAuth")]
    pub embedded_auth: bool,
    #[serde(default, rename = "prepareTrack")]
    pub prepare_track: bool,
    /// `playRadio` works: the core has an AAC decoder for Apple Music live radio streams.
    #[serde(default, rename = "liveRadio")]
    pub live_radio: bool,
    #[serde(default)]
    pub normalization: bool,
    #[serde(default, rename = "deviceSelection")]
    pub device_selection: bool,
    #[serde(default, rename = "exclusiveMode")]
    pub exclusive_mode: bool,
    #[serde(default)]
    pub equalizer: bool,
    #[serde(default, rename = "offlineCache")]
    pub offline_cache: bool,
    #[serde(default, rename = "autoCrossfade")]
    pub auto_crossfade: bool,
    #[serde(default, rename = "twoDeck")]
    pub two_deck: bool,
    #[serde(default, rename = "queueEntries")]
    pub queue_entries: bool,
    #[serde(default, rename = "vocalTimings")]
    pub vocal_timings: bool,
    #[serde(default, rename = "deviceManagement")]
    pub device_management: bool,
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum AuthFields<'a> {
    Credentials {
        username: &'a str,
        password: &'a str,
    },
    Code {
        code: &'a str,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AuthStage {
    Idle,
    Credentials,
    Code,
    Working,
    SigningIn,
    Verifying,
    Session,
}

#[derive(Deserialize)]
pub struct AuthStatus {
    pub stage: AuthStage,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Doctor {
    pub helper_present: bool,
    pub session_present: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tokens {
    pub developer_token: String,
    pub media_user_token: String,
}

#[derive(Deserialize)]
struct Response {
    id: u64,
    ok: bool,
    result: Option<Value>,
    error: Option<Fault>,
}

#[derive(Deserialize)]
struct Fault {
    code: String,
}

type Reply = Result<Value, CoreError>;

#[derive(Default)]
struct Pending {
    closed: bool,
    calls: HashMap<u64, oneshot::Sender<Reply>>,
}

struct Transport {
    pending: Mutex<Pending>,
    writer: AsyncMutex<Option<ChildStdin>>,
    next_id: AtomicU64,
}

/// A cancelled RPC (for example a superseded prewarm) never reaches the end of exchange.
/// Unregister it on drop as well as on success, without retaining its reply channel.
struct PendingCall<'a> {
    transport: &'a Transport,
    id: u64,
}

impl Drop for PendingCall<'_> {
    fn drop(&mut self) {
        self.transport.pending().calls.remove(&self.id);
    }
}

impl Transport {
    async fn read_replies(&self, stdout: impl tokio::io::AsyncRead + Unpin) {
        let mut lines = BufReader::new(stdout);
        while let Some(line) = core_line(&mut lines, 4 * 1024 * 1024).await {
            match serde_json::from_str(&line) {
                Ok(response) => self.dispatch(response),
                Err(_) => break,
            }
        }
        self.disconnect();
    }

    fn pending(&self) -> std::sync::MutexGuard<'_, Pending> {
        self.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn closed(&self) -> bool {
        self.pending().closed
    }

    fn disconnect(&self) {
        let mut pending = self.pending();
        pending.closed = true;
        for (_, reply) in pending.calls.drain() {
            let _ = reply.send(Err(CoreError::Pipe));
        }
    }

    fn dispatch(&self, response: Response) {
        let sender = self.pending().calls.remove(&response.id);
        if let Some(sender) = sender {
            let reply = if response.ok {
                Ok(response.result.unwrap_or(Value::Null))
            } else {
                Err(response.error.map_or(CoreError::Unavailable, |fault| {
                    CoreError::from_code(&fault.code)
                }))
            };
            let _ = sender.send(reply);
        }
    }

    async fn exchange<T: Serialize>(
        &self,
        method: &str,
        params: Option<&T>,
        deadline: Duration,
    ) -> Reply {
        #[derive(Serialize)]
        struct Request<'a, T> {
            id: u64,
            method: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            params: Option<&'a T>,
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        // State polls and volume ramps are tiny. Reserve the full credential buffer only
        // for auth to avoid copying sensitive fields during reallocations.
        let capacity = if method == "authSubmit" { 8192 } else { 192 };
        let mut bytes = Zeroizing::new(Vec::with_capacity(capacity));
        serde_json::to_writer(&mut *bytes, &Request { id, method, params })
            .map_err(|_| CoreError::Protocol)?;
        bytes.push(b'\n');
        if bytes.len() >= 64 * 1024 {
            return Err(CoreError::Protocol);
        }
        let (reply, receiver) = oneshot::channel();
        {
            let mut pending = self.pending();
            if pending.closed {
                return Err(CoreError::Pipe);
            }
            pending.calls.insert(id, reply);
        }
        let _pending = PendingCall { transport: self, id };
        let send = async {
            let mut guard = self.writer.lock().await;
            let writer = guard.as_mut().ok_or(std::io::ErrorKind::BrokenPipe)?;
            writer.write_all(&bytes).await?;
            writer.flush().await
        };
        let sent = timeout(RPC_TIMEOUT, send).await;
        drop(bytes);
        let result = match sent {
            Ok(Ok(())) => match timeout(deadline, receiver).await {
                Ok(reply) => reply.unwrap_or(Err(CoreError::Pipe)),
                Err(_) => Err(CoreError::Timeout),
            },
            Ok(Err(_)) => Err(CoreError::Pipe),
            Err(_) => Err(CoreError::Timeout),
        };
        if matches!(result, Err(CoreError::Pipe)) {
            self.disconnect();
        }
        result
    }
}

#[derive(Clone)]
pub struct Rpc(Arc<Transport>);

impl Rpc {
    pub async fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: Option<Value>,
    ) -> Result<T, CoreError> {
        let value = self
            .0
            .exchange(method, params.as_ref(), RPC_TIMEOUT)
            .await?;
        serde_json::from_value(value).map_err(|_| CoreError::Protocol)
    }

    /// A call the core answers only after network work of its own: `playRadio` reaches the
    /// broadcast (four requests, with a retry) before it replies, which takes longer than the
    /// usual deadline on a slow link, and a missed deadline counts as a lost core.
    pub async fn call_within<T: DeserializeOwned>(
        &self,
        method: &str,
        params: Option<Value>,
        deadline: Duration,
    ) -> Result<T, CoreError> {
        let value = self.0.exchange(method, params.as_ref(), deadline).await?;
        serde_json::from_value(value).map_err(|_| CoreError::Protocol)
    }

    pub async fn slow(&self, method: &str) -> Result<(), CoreError> {
        self.0
            .exchange::<Value>(method, None, Duration::from_secs(495))
            .await
            .map(drop)
    }

    pub async fn auth_submit(&self, fields: AuthFields<'_>) -> Result<(), CoreError> {
        self.0
            .exchange("authSubmit", Some(&fields), RPC_TIMEOUT)
            .await
            .map(drop)
    }
}

pub struct Core {
    child: Child,
    reader: JoinHandle<()>,
    pub rpc: Rpc,
    pub paths: ResolvedPaths,
    pub session_guard: Option<std::fs::File>,
    exit_logged: bool,
}

pub struct ResolvedPaths {
    pub exe: PathBuf,
    pub data: PathBuf,
    pub runtime: PathBuf,
    pub session: PathBuf,
}

impl ResolvedPaths {
    pub fn discover(settings: &CorePaths) -> Self {
        Self::discover_in(settings, &exe_dir(), &app_data())
    }

    fn discover_in(settings: &CorePaths, base: &Path, profile: &Path) -> Self {
        let bundled = base.join("native-core");
        let adjacent = base.join("amcore.exe");
        let installed = profile.join("native-core/amcore.exe");
        let exe = if settings.exe.trim().is_empty() {
            [bundled.join("amcore.exe"), adjacent.clone(), installed.clone()]
                .into_iter()
                .flat_map(|path| [path.with_file_name("amcore-juniper.exe"), path])
                .find(|path| path.is_file())
                .unwrap_or(installed)
        } else {
            base.join(settings.exe.trim())
        };
        let installed_data = exe.parent().unwrap_or(base).join("check-data");
        let data = if settings.data.trim().is_empty() {
            let default_data = profile.join("core");
            let portable = base.join("check-data");
            if installed_data.join("session").is_dir() {
                installed_data
            } else if settings.exe.trim().is_empty()
                && settings.session.trim().is_empty()
                && exe.parent() == Some(bundled.as_path())
                && !default_data.join("session").is_dir()
                && adjacent.is_file()
                && portable.join("session").is_dir()
            {
                // A full update adds native-core/ beside a legacy portable installation.
                // Keep using its session and runtime in place without moving user data.
                portable
            } else {
                default_data
            }
        } else {
            base.join(settings.data.trim())
        };
        let resolve = |setting: &str, default: &str| {
            if setting.trim().is_empty() {
                data.join(default)
            } else {
                base.join(setting.trim())
            }
        };
        let runtime = resolve(&settings.runtime, "runtime");
        let session = resolve(&settings.session, "session");
        Self {
            exe,
            data,
            runtime,
            session,
        }
    }

    pub fn runtime_ready(&self) -> bool {
        // These files are required by the Windows runtime manifest.
        [
            "libdrm_client.dll",
            "libhybris-core.dll",
            "libgcc_s_seh-1.dll",
            "libstdc++-6.dll",
            "libwinpthread-1.dll",
            "hybris-linker/q.so",
        ]
        .into_iter()
        .all(|name| self.runtime.join(name).is_file())
            && [
                "libandroidappmusic.so",
                "libCoreFP.so",
                "libstoreservicescore.so",
            ]
            .into_iter()
            .all(|name| {
                self.runtime
                    .join("rootfs/system/lib64")
                    .join(name)
                    .is_file()
            })
    }
}

impl Core {
    #[cfg(test)]
    pub(crate) fn qa_pid(&self) -> u32 {
        self.child.id().expect("running daemon")
    }

    #[cfg(test)]
    pub(crate) async fn qa_kill(&mut self) {
        self.child.kill().await.unwrap();
    }

    pub fn open(settings: &CorePaths) -> Result<Self, CoreError> {
        let paths = ResolvedPaths::discover(settings);
        if !paths.exe.is_file() {
            return Err(CoreError::Missing);
        }
        let mut cmd = Command::new(&paths.exe);
        cmd.current_dir(paths.exe.parent().unwrap_or(Path::new(".")))
            .arg("--data-dir")
            .arg(&paths.data)
            .arg("--runtime")
            .arg(&paths.runtime)
            .arg("--session")
            .arg(&paths.session)
            .args(["--app-name", APP_NAME, "--language", "en", "serve"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // The core's own errors and Go panics: into Juniper's log.
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let mut child = cmd.spawn().map_err(|error| {
            crate::journal::error("core", format!("could not start {}: {error}", paths.exe.display()));
            CoreError::Pipe
        })?;
        #[cfg(windows)]
        job::assign(&child)?;
        crate::journal::info("core", format!("started {} (pid {})", paths.exe.display(), child.id().unwrap_or(0)));
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr);
                let mut kept = 0;
                while let Some(line) = diagnostic_line(&mut lines).await {
                    let line = line.trim_end();
                    if line.trim().is_empty() {
                        continue;
                    }
                    kept += 1;
                    if kept <= crate::journal::MAX_CORE_LINES {
                        crate::journal::warn("core", line);
                    } else if kept == crate::journal::MAX_CORE_LINES + 1 {
                        crate::journal::warn("core", "more output left out");
                    }
                }
            });
        }
        let writer = child.stdin.take().ok_or(CoreError::Pipe)?;
        let stdout = child.stdout.take().ok_or(CoreError::Pipe)?;
        let rpc = Rpc(Arc::new(Transport {
            pending: Mutex::default(),
            writer: AsyncMutex::new(Some(writer)),
            next_id: AtomicU64::new(1),
        }));
        let transport = rpc.0.clone();
        let reader = tokio::spawn(async move {
            transport.read_replies(stdout).await;
        });
        Ok(Self {
            child,
            reader,
            rpc,
            paths,
            session_guard: None,
            exit_logged: false,
        })
    }

    pub fn disconnected(&mut self) -> bool {
        match self.child.try_wait() {
            Ok(None) => self.rpc.0.closed(),
            Ok(Some(status)) => {
                if !self.exit_logged {
                    self.exit_logged = true;
                    crate::journal::error("core", format!("the Native Core exited: {status}"));
                }
                true
            }
            Err(_) => true,
        }
    }

    pub async fn shutdown(mut self) {
        let close = self
            .rpc
            .0
            .exchange::<Value>("close", None, Duration::from_secs(2));
        let _ = timeout(Duration::from_secs(3), close).await;
        if let Ok(mut writer) = timeout(Duration::from_secs(1), self.rpc.0.writer.lock()).await {
            writer.take();
        }
        if timeout(Duration::from_secs(2), self.child.wait())
            .await
            .is_err()
        {
            let _ = self.child.start_kill();
        }
        self.reader.abort();
        self.rpc.0.disconnect();
    }
}

#[cfg(windows)]
mod job {
    use std::sync::OnceLock;
    use tokio::process::Child;
    use windows::Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
    };

    /// Process-lifetime Windows Job Object configured with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`,
    /// guaranteeing Native Core and its helper processes terminate even if Juniper crashes or
    /// is terminated via `TerminateProcess`.
    struct KillOnClose(isize);

    impl KillOnClose {
        fn create() -> Option<Self> {
            // SAFETY: creates an anonymous Job Object owned for the lifetime of this process.
            let handle = match unsafe { CreateJobObjectW(None, None) } {
                Ok(handle) if !handle.is_invalid() => handle,
                Ok(_) => return None,
                Err(error) => {
                    crate::journal::warn("core", format!("could not create job object: {error}"));
                    return None;
                }
            };
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: `info` matches `JobObjectExtendedLimitInformation` and its exact byte size.
            let configured = unsafe {
                SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            };
            if let Err(error) = configured {
                crate::journal::warn("core", format!("could not configure job object: {error}"));
                // SAFETY: `handle` is not stored anywhere else on failure.
                let _ = unsafe { CloseHandle(handle) };
                return None;
            }
            Some(Self(handle.0 as isize))
        }

        fn handle(&self) -> HANDLE {
            HANDLE(self.0 as *mut _)
        }
    }

    impl Drop for KillOnClose {
        fn drop(&mut self) {
            // SAFETY: this wrapper is the sole owner of the handle.
            let _ = unsafe { CloseHandle(self.handle()) };
        }
    }

    static JOB: OnceLock<Option<KillOnClose>> = OnceLock::new();

    pub fn assign(child: &Child) -> Result<(), super::CoreError> {
        // Never start an untracked helper. Core::open sets kill_on_drop
        // before spawning, so returning an error also terminates this child.
        let job = JOB.get_or_init(KillOnClose::create).as_ref().ok_or(super::CoreError::Pipe)?;
        attach(job, child)
    }

    fn attach(job: &KillOnClose, child: &Child) -> Result<(), super::CoreError> {
        let raw = child.raw_handle().ok_or(super::CoreError::Pipe)?;
        // SAFETY: both handles are valid OS handles owned by this process.
        if let Err(error) = unsafe { AssignProcessToJobObject(job.handle(), HANDLE(raw)) } {
            crate::journal::warn("core", format!("could not assign Native Core to job object: {error}"));
            return Err(super::CoreError::Pipe);
        }
        Ok(())
    }

    #[tokio::test]
    async fn closing_the_job_terminates_its_child() {
        use tokio::io::AsyncBufReadExt;
        if std::env::var_os("JUNIPER_JOB_TEST_CHILD").is_some() {
            println!("job-child-ready");
            std::thread::sleep(std::time::Duration::from_secs(30));
            return;
        }
        let job = KillOnClose::create().expect("create test job");
        let mut child = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args(["--nocapture", "--exact", "core::job::closing_the_job_terminates_its_child"])
            .env("JUNIPER_JOB_TEST_CHILD", "1")
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn().unwrap();
        assert!(attach(&job, &child).is_ok());
        let mut lines = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
        let deadline = std::time::Duration::from_secs(10);
        tokio::time::timeout(deadline, async {
            while let Some(line) = lines.next_line().await.unwrap() {
                if line.contains("job-child-ready") {
                    return;
                }
            }
            panic!("test child did not start");
        }).await.unwrap();
        assert!(child.try_wait().unwrap().is_none());
        drop(job);
        tokio::time::timeout(std::time::Duration::from_secs(5), child.wait())
            .await.expect("child outlived its job").unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_error_maps_all_playback_failure_codes() {
        for (code, expected) in [
            ("signIn", CoreError::SignIn),
            ("sessionRefresh", CoreError::SessionRefresh),
            ("setup", CoreError::Setup),
            ("unsupported", CoreError::Unsupported),
            ("busy", CoreError::Busy),
            ("network", CoreError::Network),
            ("rateLimited", CoreError::RateLimited),
            ("serverUnavailable", CoreError::ServerUnavailable),
            ("trackUnavailable", CoreError::TrackUnavailable),
            ("audioOutput", CoreError::AudioOutput),
            ("offlineStorage", CoreError::OfflineStorage),
            ("offlineTooLarge", CoreError::OfflineTooLarge),
            ("offlineSource", CoreError::OfflineSource),
            ("drm", CoreError::Drm),
            ("decode", CoreError::Decode),
            ("invalid", CoreError::Protocol),
            ("somethingElse", CoreError::Unavailable),
        ] {
            let mapped = CoreError::from_code(code);
            assert_eq!(mapped, expected, "{code}");
            assert!(!mapped.message().is_empty(), "{code}");
        }
    }

    #[test]
    fn full_update_reuses_a_legacy_portable_session_only_as_a_fallback() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        let profile = base.join("profile");
        let discover = |settings: &CorePaths| ResolvedPaths::discover_in(settings, base, &profile);
        let settings = CorePaths::default();
        let legacy = base.join("check-data");
        let bundled = base.join("native-core");
        std::fs::create_dir_all(legacy.join("session")).unwrap();
        std::fs::create_dir_all(&bundled).unwrap();
        std::fs::write(bundled.join("amcore-juniper.exe"), b"new").unwrap();
        assert_eq!(discover(&settings).data, profile.join("core"));
        std::fs::write(base.join("amcore.exe"), b"old").unwrap();
        let paths = discover(&settings);
        assert_eq!(paths.exe, bundled.join("amcore-juniper.exe"));
        assert_eq!(paths.session, legacy.join("session"));
        assert_eq!(paths.runtime, legacy.join("runtime"));
        let explicit = CorePaths {
            data: "custom".into(),
            session: "my-session".into(),
            ..Default::default()
        };
        assert_eq!(discover(&explicit).data, base.join("custom"));
        assert_eq!(discover(&explicit).session, base.join("my-session"));
        std::fs::create_dir_all(profile.join("core/session")).unwrap();
        assert_eq!(discover(&settings).data, profile.join("core"));
        std::fs::create_dir_all(bundled.join("check-data/session")).unwrap();
        assert_eq!(discover(&settings).data, bundled.join("check-data"));
    }

    #[test]
    fn hello_reports_live_radio_support() {
        let hello: Hello = serde_json::from_str(
            r#"{"protocol":1,"version":"0.2.0","formats":["alac","aac"],"liveRadio":true,"devices":["default"]}"#,
        )
        .unwrap();
        assert!(hello.live_radio);
        let without_aac: Hello =
            serde_json::from_str(r#"{"protocol":1,"version":"0.2.0","formats":["alac"]}"#).unwrap();
        assert!(!without_aac.live_radio);
    }

    #[tokio::test]
    async fn qa_core_drains_large_diagnostics_and_recovers_at_the_next_line() {
        let mut bytes = vec![b'x'; 200_000];
        bytes.extend_from_slice(b"private-suffix\n\xff\nnext\n");
        let mut reader = BufReader::with_capacity(127, bytes.as_slice());
        assert_eq!(diagnostic_line(&mut reader).await.unwrap(), "Oversized diagnostic omitted");
        assert_eq!(diagnostic_line(&mut reader).await.unwrap(), "Invalid UTF-8 diagnostic omitted");
        assert_eq!(diagnostic_line(&mut reader).await.unwrap(), "next\n");
        assert!(diagnostic_line(&mut reader).await.is_none());
    }

    #[test]
    fn qa_rpc_bounds_frames_and_disconnects_on_truncation() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        for end in ["{".to_string(), "{\"id\":1,\"ok\":true}".into(), " ".repeat(4 * 1024 * 1024 + 1) + "{\"id\":1,\"ok\":true}\n"] {
            let transport = Transport {
                pending: Mutex::default(), writer: AsyncMutex::new(None), next_id: AtomicU64::new(1),
            };
            let (first, mut a) = oneshot::channel();
            let (second, mut b) = oneshot::channel();
            transport.pending().calls.extend([(1, first), (2, second)]);
            let input = format!("{{\"id\":9,\"ok\":true}}\n{{\"id\":2,\"ok\":true,\"result\":42}}\r\n{{\"id\":2,\"ok\":false}}\n{end}");
            rt.block_on(transport.read_replies(input.as_bytes()));
            assert_eq!(b.try_recv().unwrap().unwrap(), Value::from(42));
            assert_eq!(a.try_recv().unwrap(), Err(CoreError::Pipe));
            assert!(transport.closed() && transport.pending().calls.is_empty());
        }
    }

    #[test]
    fn cancelled_rpc_unregisters_without_a_reply() {
        let transport = Transport {
            pending: Mutex::default(), writer: AsyncMutex::new(None), next_id: AtomicU64::new(1),
        };
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        rt.block_on(async {
            let _blocked = transport.writer.lock().await;
            let exchange = transport.exchange::<Value>("state", None, RPC_TIMEOUT);
            tokio::select! {
                biased;
                _ = exchange => panic!("writer must still be locked"),
                _ = tokio::task::yield_now() => {},
            }
            assert!(transport.pending.lock().unwrap().calls.is_empty());
        });
    }

    #[test]
    fn replies_match_request_ids_and_pipe_failure_drains_pending_calls() {
        let transport = Transport {
            pending: Mutex::default(),
            writer: AsyncMutex::new(None),
            next_id: AtomicU64::new(1),
        };
        let (first, mut a) = oneshot::channel();
        let (second, mut b) = oneshot::channel();
        transport
            .pending
            .lock()
            .unwrap()
            .calls
            .extend([(1, first), (2, second)]);
        transport.dispatch(Response {
            id: 2,
            ok: true,
            result: Some(Value::from(42)),
            error: None,
        });
        assert_eq!(b.try_recv().unwrap().unwrap(), Value::from(42));
        assert!(a.try_recv().is_err());
        transport.disconnect();
        assert_eq!(a.try_recv().unwrap(), Err(CoreError::Pipe));
    }
}
