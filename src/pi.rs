use serde_json::{Value, json};
use std::{
    env,
    ffi::OsString,
    io::{self, BufRead, BufReader, Write},
    path::{self, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Guide,
    DryRun,
    Drive,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Guide => "guide",
            Self::DryRun => "dry-run",
            Self::Drive => "drive",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Guide => "Guide",
            Self::DryRun => "Dry-run",
            Self::Drive => "Drive",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum PiEvent {
    Ready,
    Started,
    Text(String),
    Tool(String),
    Confirm { id: String, message: String },
    Finished,
    Error(String),
    Disconnected,
}

const STATE_ID: &str = "freefall-state";

fn path_dirs() -> Vec<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path)
        .filter(|p| p.is_absolute())
        .collect()
}

fn env_file_override(value: Option<OsString>) -> Option<PathBuf> {
    value
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .and_then(|p| path::absolute(p).ok())
}

fn resolve_node(pi_node: Option<OsString>, dirs: &[PathBuf]) -> io::Result<PathBuf> {
    let binary = if cfg!(windows) { "node.exe" } else { "node" };
    env_file_override(pi_node)
        .or_else(|| dirs.iter().map(|p| p.join(binary)).find(|p| p.is_file()))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Node.js not found"))
}

fn resolve_cli(
    pi_cli: Option<OsString>,
    dirs: &[PathBuf],
    appdata: Option<OsString>,
) -> io::Result<PathBuf> {
    const ENTRYPOINTS: [&str; 2] = [
        "node_modules/@earendil-works/pi-coding-agent/dist/bundle/cli.js",
        "node_modules/@earendil-works/pi-coding-agent/dist/cli.js",
    ];
    let npm = appdata.map(|p| PathBuf::from(p).join("npm"));
    env_file_override(pi_cli)
        .or_else(|| {
            dirs.iter()
                .chain(npm.as_ref())
                .filter(|p| p.is_absolute())
                .flat_map(|dir| ENTRYPOINTS.into_iter().map(move |rel| dir.join(rel)))
                .find(|p| p.is_file())
        })
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Pi npm CLI not found"))
}

fn resolve_computer_extension(
    override_path: Option<OsString>,
    agent_dir: Option<OsString>,
    home_dir: Option<PathBuf>,
) -> io::Result<PathBuf> {
    env_file_override(override_path)
        .or_else(|| {
            agent_dir
                .filter(|dir| !dir.is_empty())
                .map(PathBuf::from)
                .or_else(|| home_dir.map(|home| home.join(".pi/agent")))
                .map(|dir| dir.join("npm/node_modules/pi-agent-computer-use/src/index.ts"))
                .filter(|p| p.is_file())
                .and_then(|p| path::absolute(p).ok())
        })
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Computer Use extension not found"))
}

fn resolve_guard_extension(
    override_path: Option<OsString>,
    exe: Option<PathBuf>,
    cwd: Option<PathBuf>,
    manifest_dir: PathBuf,
) -> io::Result<PathBuf> {
    let exe_ancestors = exe
        .as_deref()
        .and_then(|p| p.parent())
        .into_iter()
        .flat_map(|dir| {
            dir.ancestors()
                .take(4)
                .map(|ancestor| ancestor.join("bridge/freefall-guard.ts"))
        });
    override_path
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .into_iter()
        .chain(exe_ancestors)
        .chain(cwd.map(|dir| dir.join("bridge/freefall-guard.ts")))
        .chain(std::iter::once(
            manifest_dir.join("bridge/freefall-guard.ts"),
        ))
        .filter_map(|p| path::absolute(p).ok())
        .find(|p| p.is_file())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "Freefall guard extension not found",
            )
        })
}

fn pi_command(mode: Mode) -> io::Result<Command> {
    let dirs = path_dirs();
    let node = resolve_node(env::var_os("PI_NODE"), &dirs)?;
    let cli = resolve_cli(env::var_os("PI_CLI"), &dirs, env::var_os("APPDATA"))?;
    let computer = resolve_computer_extension(
        env::var_os("COMPUTER_USE_EXTENSION"),
        env::var_os("PI_CODING_AGENT_DIR"),
        env::home_dir(),
    )?;
    let guard = resolve_guard_extension(
        env::var_os("FREEFALL_GUARD_EXTENSION"),
        env::current_exe().ok(),
        env::current_dir().ok(),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")),
    )?;
    let tools = match mode {
        Mode::Drive => "computer_read,computer_search,computer_click,computer_window,computer_type",
        Mode::Guide | Mode::DryRun => "computer_read,computer_search",
    };

    let mut command = Command::new(node);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command.current_dir(env::temp_dir());
    command
        .arg(cli)
        .args([
            "--mode",
            "rpc",
            "--no-context-files",
            "--no-skills",
            "--no-extensions",
            "--no-mcp",
            "--tools",
            tools,
            "--no-themes",
            "--no-session",
            "--no-prompt-templates",
        ])
        .arg("-e")
        .arg(computer)
        .arg("-e")
        .arg(guard)
        .env("FREEFALL_MODE", mode.name());
    Ok(command)
}

#[cfg(windows)]
mod job {
    use std::{io, mem::size_of, os::windows::io::AsRawHandle, process::Child};
    use windows::Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
    };

    pub(super) struct JobHandle(HANDLE);

    // An owned Win32 job object handle has no thread affinity and can be closed from any thread.
    unsafe impl Send for JobHandle {}
    unsafe impl Sync for JobHandle {}

    impl Drop for JobHandle {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    pub(super) fn attach(child: &Child) -> io::Result<JobHandle> {
        unsafe {
            let raw = CreateJobObjectW(None, None).map_err(io::Error::other)?;
            let job = JobHandle(raw);
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
            .map_err(io::Error::other)?;
            AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle()))
                .map_err(io::Error::other)?;
            Ok(job)
        }
    }
}

#[cfg(windows)]
fn acquire_drive_mutex() -> io::Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows::{
        Win32::{
            Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
            System::Threading::CreateMutexW,
        },
        core::HSTRING,
    };

    #[cfg(not(test))]
    let name = HSTRING::from(r"Local\pi-freefall-drive");
    #[cfg(test)]
    let name = HSTRING::from(format!(
        r"Local\pi-freefall-drive-test-{}",
        std::process::id()
    ));
    unsafe {
        let raw = CreateMutexW(None, false, &name).map_err(|e| {
            io::Error::other(format!("Drive の排他制御を開始できませんでした: {e}"))
        })?;
        let status = GetLastError();
        let handle = OwnedHandle::from_raw_handle(raw.0);
        if status == ERROR_ALREADY_EXISTS {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "この Windows セッションでは別の Drive が実行中です。先にそちらを終了してください。",
            ));
        }
        Ok(handle)
    }
}

enum Outbound {
    Frame(Value),
    HandshakeComplete,
    Stop,
}

pub struct PiClient {
    child: Arc<Mutex<Child>>,
    #[cfg(windows)]
    job: Option<job::JobHandle>,
    #[cfg(windows)]
    _drive_mutex: Option<std::os::windows::io::OwnedHandle>,
    ready: Arc<AtomicBool>,
    tx: mpsc::Sender<Outbound>,
    writer: Option<thread::JoinHandle<()>>,
}

impl PiClient {
    pub fn start(mode: Mode, on_event: impl Fn(PiEvent) + Send + 'static) -> io::Result<Self> {
        Self::spawn(|| pi_command(mode), mode, on_event)
    }

    fn spawn(
        command: impl FnOnce() -> io::Result<Command>,
        mode: Mode,
        on_event: impl Fn(PiEvent) + Send + 'static,
    ) -> io::Result<Self> {
        #[cfg(windows)]
        let drive_mutex = (mode == Mode::Drive)
            .then(acquire_drive_mutex)
            .transpose()?;
        let mut child = command()?
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        #[cfg(windows)]
        let job = match job::attach(&child) {
            Ok(job) => Some(job),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };
        let input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        let ready = Arc::new(AtomicBool::new(false));
        let mut client = Self {
            child: Arc::new(Mutex::new(child)),
            #[cfg(windows)]
            job,
            #[cfg(windows)]
            _drive_mutex: drive_mutex,
            ready: ready.clone(),
            tx: tx.clone(),
            writer: None,
        };
        let process = client.child.clone();
        let writer = thread::Builder::new().spawn(move || {
            if write_commands(input, rx).is_err() {
                let _ = process.lock().unwrap().kill();
            }
        })?;
        client.writer = Some(writer);
        thread::Builder::new().spawn(move || {
            read_events(BufReader::new(output), &tx, mode, move |event| {
                match &event {
                    PiEvent::Ready => ready.store(true, Ordering::Release),
                    PiEvent::Disconnected => ready.store(false, Ordering::Release),
                    _ => {}
                }
                on_event(event);
            });
        })?;
        client.send(json!({"type":"get_state","id":STATE_ID}))?;
        Ok(client)
    }

    fn send(&self, frame: Value) -> io::Result<()> {
        self.tx
            .send(Outbound::Frame(frame))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "Pi disconnected"))
    }

    pub fn prompt(&self, message: &str) -> io::Result<()> {
        if message.trim_start().starts_with('/') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Slash commands are disabled",
            ));
        }
        if !self.ready.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "Pi is not ready",
            ));
        }
        self.send(json!({"type":"prompt","message":message}))
    }

    pub fn abort(&self) -> io::Result<()> {
        self.send(json!({"type":"abort"}))
    }

    pub fn confirm(&self, id: &str, confirmed: bool) -> io::Result<()> {
        self.send(json!({"type":"extension_ui_response","id":id,"confirmed":confirmed}))
    }
}

impl Drop for PiClient {
    fn drop(&mut self) {
        let _ = self.tx.send(Outbound::Stop);
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
        {
            let mut child = self
                .child
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let deadline = Instant::now() + Duration::from_millis(200);
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) if Instant::now() < deadline => {
                        let remaining = deadline.saturating_duration_since(Instant::now());
                        thread::sleep(remaining.min(Duration::from_millis(10)));
                    }
                    _ => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                }
            }
        }
        #[cfg(windows)]
        drop(self.job.take());
    }
}

fn write_commands(mut input: impl Write, rx: mpsc::Receiver<Outbound>) -> io::Result<()> {
    let mut deadline = Some(Instant::now() + Duration::from_secs(30));
    loop {
        let command = match deadline {
            Some(end) => rx
                .recv_timeout(end.saturating_duration_since(Instant::now()))
                .map_err(|_| io::ErrorKind::TimedOut)?,
            None => rx.recv().map_err(|_| io::ErrorKind::BrokenPipe)?,
        };
        match command {
            Outbound::Frame(frame) => writeln!(input, "{frame}")?,
            Outbound::HandshakeComplete => deadline = None,
            Outbound::Stop => return Ok(()),
        }
    }
}

fn read_events(
    mut output: impl BufRead,
    tx: &mpsc::Sender<Outbound>,
    mode: Mode,
    emit: impl Fn(PiEvent),
) {
    let mut ready = false;
    let mut guarded = false;
    let mut turn_error: Option<String> = None;
    let mut raw = Vec::new();
    loop {
        raw.clear();
        match output.read_until(b'\n', &mut raw) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let line = String::from_utf8_lossy(&raw);
        let Ok(frame) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        match frame["type"].as_str().unwrap_or_default() {
            "response" if frame["command"] == "get_state" => {
                if ready || frame["id"] != STATE_ID {
                    continue;
                }
                if !guarded || frame["success"] != true || !frame["data"].is_object() {
                    emit(PiEvent::Error("Pi initialization failed".into()));
                    break;
                }
                ready = true;
                let _ = tx.send(Outbound::HandshakeComplete);
                emit(PiEvent::Ready);
            }
            "extension_ui_request" => {
                let method = frame["method"].as_str().unwrap_or_default();
                if method == "setStatus" && frame["statusKey"] == "freefall-guard" {
                    guarded = frame["statusText"] == mode.name();
                    continue;
                }
                if !matches!(method, "select" | "confirm" | "input" | "editor") {
                    continue;
                }
                let Some(id) = frame["id"].as_str() else {
                    continue;
                };
                if ready
                    && method == "confirm"
                    && let Some(message) = frame["message"].as_str()
                {
                    let title = frame["title"].as_str().unwrap_or_default();
                    emit(PiEvent::Confirm {
                        id: id.into(),
                        message: if title.is_empty() {
                            message.into()
                        } else {
                            format!("{title}\n{message}")
                        },
                    });
                } else {
                    let _ = tx.send(Outbound::Frame(json!({
                        "type":"extension_ui_response","id":id,"cancelled":true
                    })));
                }
            }
            _ if !ready => continue,
            "response" if frame["success"] == false => {
                emit(PiEvent::Error("Pi command failed".into()));
            }
            "response"
                if frame["command"] == "prompt" && frame["data"]["disposition"] == "handled" =>
            {
                emit(PiEvent::Finished)
            }
            "agent_start" => {
                turn_error = None;
                emit(PiEvent::Started);
            }
            "auto_retry_start" => turn_error = None,
            "message_update" => {
                let update = &frame["assistantMessageEvent"];
                if update["type"] == "text_delta"
                    && let Some(delta) = update["delta"].as_str()
                {
                    emit(PiEvent::Text(delta.into()));
                }
            }
            "tool_execution_start" => {
                if let Some(name) = frame["toolName"].as_str() {
                    emit(PiEvent::Tool(name.into()));
                }
            }
            "message_end" => {
                turn_error = (frame["message"]["stopReason"] == "error")
                    .then(|| "Pi model request failed".into());
            }
            "agent_settled" => {
                if let Some(err) = turn_error.take() {
                    emit(PiEvent::Error(err));
                } else {
                    emit(PiEvent::Finished);
                }
            }
            _ => {}
        }
    }
    let _ = tx.send(Outbound::Stop);
    emit(PiEvent::Disconnected);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[cfg(windows)]
    #[test]
    fn drive_is_exclusive_until_client_drop_but_read_only_modes_can_coexist() {
        let start = |mode| {
            PiClient::spawn(
                || {
                    let mut command = Command::new("node");
                    command.args(["-e", "process.stdin.resume()"]);
                    Ok(command)
                },
                mode,
                |_| {},
            )
        };
        let drive = start(Mode::Drive).unwrap();
        let _guide = start(Mode::Guide).unwrap();
        let _dry_run = start(Mode::DryRun).unwrap();
        let error = start(Mode::Drive).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        drop(drive);
        let _next = start(Mode::Drive).unwrap();
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = env::temp_dir().join(format!("pi-freefall-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn run_read_events(frames: &[u8], mode: Mode) -> (Vec<PiEvent>, Vec<Value>) {
        let (tx, rx) = mpsc::channel();
        let (events, received) = mpsc::channel();
        read_events(frames, &tx, mode, move |e| events.send(e).unwrap());
        let mut bytes = Vec::new();
        write_commands(&mut bytes, rx).unwrap();
        let outbound = String::from_utf8(bytes)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect();
        (received.iter().collect(), outbound)
    }

    #[test]
    fn resolves_node_and_cli_overrides_and_fallbacks() {
        let root = TempDir::new("cli-discovery");
        let custom_node = root.0.join("custom-node");
        let custom_cli = root.0.join("custom-cli.js");
        fs::write(&custom_node, b"").unwrap();
        fs::write(&custom_cli, b"").unwrap();

        assert_eq!(
            resolve_node(Some(custom_node.as_os_str().to_os_string()), &[]).unwrap(),
            custom_node
        );
        assert_eq!(
            resolve_cli(Some(custom_cli.as_os_str().to_os_string()), &[], None).unwrap(),
            custom_cli
        );

        let path_dir = root.0.join("path-bin");
        let node_name = if cfg!(windows) { "node.exe" } else { "node" };
        fs::create_dir_all(&path_dir).unwrap();
        fs::write(path_dir.join(node_name), b"").unwrap();
        assert_eq!(
            resolve_node(
                Some(OsString::from(root.0.join("missing-node"))),
                std::slice::from_ref(&path_dir)
            )
            .unwrap(),
            path_dir.join(node_name)
        );

        let appdata = root.0.join("appdata");
        let dist_cli = appdata.join("npm/node_modules/@earendil-works/pi-coding-agent/dist/cli.js");
        fs::create_dir_all(dist_cli.parent().unwrap()).unwrap();
        fs::write(&dist_cli, b"").unwrap();
        assert_eq!(
            resolve_cli(None, &[], Some(appdata.as_os_str().to_os_string())).unwrap(),
            dist_cli
        );

        let bundle_cli =
            path_dir.join("node_modules/@earendil-works/pi-coding-agent/dist/bundle/cli.js");
        let unbundled_cli =
            path_dir.join("node_modules/@earendil-works/pi-coding-agent/dist/cli.js");
        fs::create_dir_all(bundle_cli.parent().unwrap()).unwrap();
        fs::write(&unbundled_cli, b"").unwrap();
        fs::write(&bundle_cli, b"").unwrap();
        assert_eq!(
            resolve_cli(
                Some(OsString::from(root.0.join("missing-cli.js"))),
                &[path_dir],
                Some(appdata.as_os_str().to_os_string()),
            )
            .unwrap(),
            bundle_cli
        );
    }

    #[test]
    fn streams_only_public_fields_after_matching_handshake() {
        let frames = r#"diagnostic secret
{"type":"response","command":"get_state","id":"other","success":true,"data":{}}
{"type":"response","command":"abort","id":"freefall-state","success":true}
{"type":"agent_start"}
{"type":"extension_ui_request","method":"setStatus","id":"guard","statusKey":"freefall-guard","statusText":"guide"}
{"type":"response","command":"get_state","id":"freefall-state","success":true,"data":{}}
{"type":"agent_start"}
{"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","delta":"secret"}}
{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"こんにちは\n"}}
{"type":"tool_execution_start","toolName":"example","args":{"password":"secret"}}
{"type":"extension_ui_request","method":"confirm","id":"a","title":"Allow?","message":"Details"}
{"type":"extension_ui_request","method":"input","id":"b"}
{"type":"agent_end"}
{"type":"agent_settled","aborted":true}
{"type":"response","command":"prompt","success":false,"error":"secret"}
"#;
        let (events, outbound) = run_read_events(frames.as_bytes(), Mode::Guide);
        assert_eq!(
            events,
            [
                PiEvent::Ready,
                PiEvent::Started,
                PiEvent::Text("こんにちは\n".into()),
                PiEvent::Tool("example".into()),
                PiEvent::Confirm {
                    id: "a".into(),
                    message: "Allow?\nDetails".into()
                },
                PiEvent::Finished,
                PiEvent::Error("Pi command failed".into()),
                PiEvent::Disconnected,
            ]
        );
        assert_eq!(
            outbound,
            [json!({"type":"extension_ui_response","id":"b","cancelled":true})]
        );
    }

    #[test]
    fn retries_transient_message_error_before_settling() {
        let frames = concat!(
            r#"{"type":"extension_ui_request","method":"setStatus","id":"guard","statusKey":"freefall-guard","statusText":"guide"}"#,
            "\n",
            r#"{"type":"response","command":"get_state","id":"freefall-state","success":true,"data":{}}"#,
            "\n",
            r#"{"type":"agent_start"}"#,
            "\n",
            r#"{"type":"message_end","message":{"role":"assistant","stopReason":"error"}}"#,
            "\n",
            r#"{"type":"auto_retry_start","attempt":1,"maxAttempts":3}"#,
            "\n",
            r#"{"type":"message_end","message":{"role":"assistant","stopReason":"stop"}}"#,
            "\n",
            r#"{"type":"agent_settled","aborted":false}"#,
            "\n",
        );
        let (events, outbound) = run_read_events(frames.as_bytes(), Mode::Guide);
        assert_eq!(
            events,
            [
                PiEvent::Ready,
                PiEvent::Started,
                PiEvent::Finished,
                PiEvent::Disconnected,
            ]
        );
        assert!(outbound.is_empty());
    }

    #[test]
    fn emits_error_when_message_error_persists_at_agent_settled() {
        let frames = concat!(
            r#"{"type":"extension_ui_request","method":"setStatus","id":"guard","statusKey":"freefall-guard","statusText":"guide"}"#,
            "\n",
            r#"{"type":"response","command":"get_state","id":"freefall-state","success":true,"data":{}}"#,
            "\n",
            r#"{"type":"agent_start"}"#,
            "\n",
            r#"{"type":"message_end","message":{"role":"assistant","stopReason":"error"}}"#,
            "\n",
            r#"{"type":"agent_settled","aborted":false}"#,
            "\n",
        );
        let (events, outbound) = run_read_events(frames.as_bytes(), Mode::Guide);
        assert_eq!(
            events,
            [
                PiEvent::Ready,
                PiEvent::Started,
                PiEvent::Error("Pi model request failed".into()),
                PiEvent::Disconnected,
            ]
        );
        assert!(outbound.is_empty());
    }

    #[test]
    fn ignores_fire_and_forget_ui_requests_and_cancels_preready_confirm() {
        let frames = concat!(
            r#"{"type":"extension_ui_request","method":"notify","id":"n1","message":"Starting"}"#,
            "\n",
            r#"{"type":"extension_ui_request","method":"setStatus","id":"s1","statusKey":"k","statusText":"v"}"#,
            "\n",
            r#"{"type":"extension_ui_request","method":"setStatus","id":"guard","statusKey":"freefall-guard","statusText":"guide"}"#,
            "\n",
            r#"{"type":"extension_ui_request","method":"setTitle","id":"t1","title":"Pi"}"#,
            "\n",
            r#"{"type":"extension_ui_request","method":"setWidget","id":"w1","widgetKey":"k","widgetLines":["a"]}"#,
            "\n",
            r#"{"type":"extension_ui_request","method":"set_editor_text","id":"e1","text":"hi"}"#,
            "\n",
            r#"{"type":"extension_ui_request","method":"confirm","id":"c0","title":"Early","message":"Allow?"}"#,
            "\n",
            r#"{"type":"response","command":"get_state","id":"freefall-state","success":true,"data":{}}"#,
            "\n",
            r#"{"type":"extension_ui_request","method":"notify","id":"n2","message":"Done"}"#,
            "\n",
            r#"{"type":"extension_ui_request","method":"setStatus","id":"s2","statusKey":"k","statusText":"v2"}"#,
            "\n",
            r#"{"type":"extension_ui_request","method":"setTitle","id":"t2","title":"Pi 2"}"#,
            "\n",
        );
        let (events, outbound) = run_read_events(frames.as_bytes(), Mode::Guide);
        assert_eq!(events, [PiEvent::Ready, PiEvent::Disconnected]);
        assert_eq!(
            outbound,
            [json!({"type":"extension_ui_response","id":"c0","cancelled":true})]
        );
    }

    #[test]
    fn survives_invalid_utf8_lines_before_valid_jsonl() {
        let mut frames = Vec::new();
        frames.extend_from_slice(b"bad utf8 \xff\xfe\xfd\n");
        frames.extend_from_slice(
            br#"{"type":"extension_ui_request","method":"setStatus","id":"guard","statusKey":"freefall-guard","statusText":"guide"}"#,
        );
        frames.push(b'\n');
        frames.extend_from_slice(
            br#"{"type":"response","command":"get_state","id":"freefall-state","success":true,"data":{}}"#,
        );
        frames.push(b'\n');
        frames.extend_from_slice(b"\x80\x81 invalid line\n");
        frames.extend_from_slice(br#"{"type":"agent_start"}"#);
        frames.push(b'\n');
        let (events, outbound) = run_read_events(&frames, Mode::Guide);
        assert_eq!(
            events,
            [PiEvent::Ready, PiEvent::Started, PiEvent::Disconnected]
        );
        assert!(outbound.is_empty());
    }

    #[test]
    fn state_alone_or_a_different_guard_mode_never_enables_prompts() {
        let state_only =
            br#"{"type":"response","command":"get_state","id":"freefall-state","success":true,"data":{}}"#;
        let (events, outbound) = run_read_events(state_only, Mode::Guide);
        assert_eq!(
            events,
            [
                PiEvent::Error("Pi initialization failed".into()),
                PiEvent::Disconnected,
            ]
        );
        assert!(outbound.is_empty());

        let wrong_mode = concat!(
            r#"{"type":"extension_ui_request","method":"setStatus","id":"guard","statusKey":"freefall-guard","statusText":"drive"}"#,
            "\n",
            r#"{"type":"response","command":"get_state","id":"freefall-state","success":true,"data":{}}"#,
            "\n",
        );
        let (events, outbound) = run_read_events(wrong_mode.as_bytes(), Mode::Guide);
        assert_eq!(
            events,
            [
                PiEvent::Error("Pi initialization failed".into()),
                PiEvent::Disconnected,
            ]
        );
        assert!(outbound.is_empty());

        let node = resolve_node(env::var_os("PI_NODE"), &path_dirs())
            .unwrap_or_else(|_| PathBuf::from(if cfg!(windows) { "node.exe" } else { "node" }));
        let mut command = Command::new(node);
        command.arg("-e").arg(r#"
            const lines = require('readline').createInterface({input:process.stdin});
            const send = frame => console.log(JSON.stringify(frame));
            lines.on('line', line => {
                const req = JSON.parse(line);
                if (req.type === 'get_state') {
                    send({type:'extension_ui_request',method:'setStatus',id:'guard',statusKey:'freefall-guard',statusText:'drive'});
                    send({type:'response',command:req.type,id:req.id,success:true,data:{}});
                }
            });
        "#);
        let (tx, rx) = mpsc::channel();
        let client = PiClient::spawn(
            || Ok(command),
            Mode::Guide,
            move |event| {
                let _ = tx.send(event);
            },
        )
        .unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            PiEvent::Error("Pi initialization failed".into())
        );
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            PiEvent::Disconnected
        );
        assert_eq!(
            client.prompt("hello").unwrap_err().kind(),
            io::ErrorKind::NotConnected
        );
    }

    #[test]
    fn prompt_confirmation_and_abort_are_separate_rpc_frames() {
        let node = resolve_node(env::var_os("PI_NODE"), &path_dirs())
            .unwrap_or_else(|_| PathBuf::from(if cfg!(windows) { "node.exe" } else { "node" }));
        let mut command = Command::new(node);
        command.arg("-e").arg(r#"
            const lines = require('readline').createInterface({input:process.stdin});
            const send = frame => console.log(JSON.stringify(frame));
            lines.on('line', line => {
                const req = JSON.parse(line);
                switch (req.type) {
                    case 'get_state':
                        send({type:'extension_ui_request',method:'setStatus',id:'guard',statusKey:'freefall-guard',statusText:'guide'});
                        send({type:'response',command:req.type,id:req.id,success:true,data:{}});
                        break;
                    case 'prompt':
                        send({type:'message_update',assistantMessageEvent:{type:'text_delta',delta:req.message}});
                        send({type:'extension_ui_request',method:'confirm',id:'123',message:'Proceed?'});
                        break;
                    case 'extension_ui_response':
                        if (req.id === '123' && req.confirmed === false) send({type:'agent_start'});
                        break;
                    case 'abort':
                        send({type:'agent_settled',aborted:true});
                        break;
                }
            });
        "#);
        let (tx, rx) = mpsc::channel();
        let client = PiClient::spawn(
            || Ok(command),
            Mode::Guide,
            move |event| {
                let _ = tx.send(event);
            },
        )
        .unwrap();
        let next = || rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(next(), PiEvent::Ready);
        assert_eq!(
            client.prompt("/help").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            client.prompt("  /compact").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        let message = "line\n{\"type\":\"abort\"}\n%PATH% & | 日本語";
        client.prompt(message).unwrap();
        assert_eq!(next(), PiEvent::Text(message.into()));
        assert_eq!(
            next(),
            PiEvent::Confirm {
                id: "123".into(),
                message: "Proceed?".into()
            }
        );
        client.confirm("123", false).unwrap();
        assert_eq!(next(), PiEvent::Started);
        client.abort().unwrap();
        assert_eq!(next(), PiEvent::Finished);
        drop(client);
        assert_eq!(next(), PiEvent::Disconnected);
    }

    #[test]
    #[ignore = "requires Node.js and global Pi npm installation"]
    fn pi_handshake_without_prompt() {
        let (tx, rx) = mpsc::channel();
        let client = PiClient::start(Mode::Guide, move |event| {
            let _ = tx.send(event);
        })
        .unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(35)).unwrap(),
            PiEvent::Ready
        );
        client.abort().unwrap();
        drop(client);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            PiEvent::Disconnected
        );
    }
}
