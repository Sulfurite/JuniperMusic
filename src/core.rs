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
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, Command},
    sync::{Mutex as AsyncMutex, oneshot},
    task::JoinHandle,
    time::timeout,
};
use zeroize::Zeroizing;

const RPC_TIMEOUT: Duration = Duration::from_secs(5);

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
        self.transport.pending.lock().unwrap().calls.remove(&self.id);
    }
}

impl Transport {
    fn closed(&self) -> bool {
        self.pending.lock().unwrap().closed
    }

    fn disconnect(&self) {
        let mut pending = self.pending.lock().unwrap();
        pending.closed = true;
        for (_, reply) in pending.calls.drain() {
            let _ = reply.send(Err(CoreError::Pipe));
        }
    }

    fn dispatch(&self, response: Response) {
        let sender = self.pending.lock().unwrap().calls.remove(&response.id);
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
            let mut pending = self.pending.lock().unwrap();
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
        crate::journal::info("core", format!("started {} (pid {})", paths.exe.display(), child.id().unwrap_or(0)));
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                let mut kept = 0;
                while let Ok(Some(line)) = lines.next_line().await {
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
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                match serde_json::from_str(&line) {
                    Ok(response) => transport.dispatch(response),
                    Err(_) => break,
                }
            }
            transport.disconnect();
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
        self.rpc.0.writer.lock().await.take();
        if timeout(Duration::from_secs(2), self.child.wait())
            .await
            .is_err()
        {
            let _ = self.child.kill().await;
        }
        self.reader.abort();
        self.rpc.0.disconnect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
