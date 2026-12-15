use serde_json::{Value, json};
use std::{
    env,
    io::{self, BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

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

fn pi_command() -> io::Result<Command> {
    let path = env::var_os("PATH").unwrap_or_default();
    let dirs = env::split_paths(&path)
        .filter(|p| p.is_absolute())
        .collect::<Vec<_>>();
    let node = dirs
        .iter()
        .map(|p| p.join("node.exe"))
        .find(|p| p.is_file())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Node.js not found"))?;
    let npm = env::var_os("APPDATA").map(|p| PathBuf::from(p).join("npm"));
    let cli = dirs
        .into_iter()
        .chain(npm)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("node_modules/@earendil-works/pi-coding-agent/dist/bundle/cli.js"))
        .find(|p| p.is_file())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Pi npm CLI not found"))?;

    let mut command = Command::new(node);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command.arg(cli).args([
        "--mode",
        "rpc",
        "--no-context-files",
        "--no-skills",
        "--no-extensions",
        "--no-mcp",
        "--no-tools",
        "--exclude-tools",
        "*",
        "--no-themes",
        "--no-session",
        "--no-prompt-templates",
    ]);
    Ok(command)
}

enum Outbound {
    Frame(Value),
    HandshakeComplete,
    Stop,
}

pub struct PiClient {
    child: Arc<Mutex<Child>>,
    tx: mpsc::Sender<Outbound>,
}

impl PiClient {
    pub fn start(on_event: impl Fn(PiEvent) + Send + 'static) -> io::Result<Self> {
        Self::spawn(pi_command()?, on_event)
    }

    fn spawn(
        mut command: Command,
        on_event: impl Fn(PiEvent) + Send + 'static,
    ) -> io::Result<Self> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        let client = Self {
            child: Arc::new(Mutex::new(child)),
            tx: tx.clone(),
        };
        let process = client.child.clone();
        thread::Builder::new().spawn(move || {
            if write_commands(input, rx).is_err() {
                let _ = process.lock().unwrap().kill();
            }
        })?;
        thread::Builder::new().spawn(move || {
            read_events(BufReader::new(output), &tx, on_event);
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
        let mut child = self.child.lock().unwrap();
        let _ = child.kill();
        let _ = child.wait();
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

fn read_events(output: impl BufRead, tx: &mpsc::Sender<Outbound>, emit: impl Fn(PiEvent)) {
    let mut ready = false;
    for line in output.lines().map_while(Result::ok) {
        let Ok(frame) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        match frame["type"].as_str().unwrap_or_default() {
            "response" if frame["command"] == "get_state" => {
                if ready || frame["id"] != STATE_ID {
                    continue;
                }
                if frame["success"] != true || !frame["data"].is_object() {
                    emit(PiEvent::Error("Pi initialization failed".into()));
                    break;
                }
                ready = true;
                let _ = tx.send(Outbound::HandshakeComplete);
                emit(PiEvent::Ready);
            }
            "extension_ui_request" => {
                let Some(id) = frame["id"].as_str() else {
                    continue;
                };
                if frame["method"] == "confirm"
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
            "agent_start" => emit(PiEvent::Started),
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
            "message_end" if frame["message"]["stopReason"] == "error" => {
                emit(PiEvent::Error("Pi model request failed".into()));
            }
            "agent_settled" => emit(PiEvent::Finished),
            _ => {}
        }
    }
    let _ = tx.send(Outbound::Stop);
    emit(PiEvent::Disconnected);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_only_public_fields_after_matching_handshake() {
        let frames = r#"diagnostic secret
{"type":"response","command":"get_state","id":"other","success":true,"data":{}}
{"type":"response","command":"abort","id":"freefall-state","success":true}
{"type":"agent_start"}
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
        let (tx, rx) = mpsc::channel();
        let (events, received) = mpsc::channel();
        read_events(frames.as_bytes(), &tx, move |e| events.send(e).unwrap());
        assert_eq!(
            received.iter().collect::<Vec<_>>(),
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
        let mut bytes = Vec::new();
        write_commands(&mut bytes, rx).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap(),
            json!({"type":"extension_ui_response","id":"b","cancelled":true})
        );
    }

    #[test]
    #[ignore = "requires Node.js"]
    fn prompt_confirmation_and_abort_are_separate_rpc_frames() {
        let mut command = Command::new("node.exe");
        command.arg("-e").arg(r#"
            const lines = require('readline').createInterface({input:process.stdin});
            const send = frame => console.log(JSON.stringify(frame));
            lines.on('line', line => {
                const req = JSON.parse(line);
                switch (req.type) {
                    case 'get_state':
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
        let client = PiClient::spawn(command, move |event| {
            let _ = tx.send(event);
        })
        .unwrap();
        let next = || rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(next(), PiEvent::Ready);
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
    }

    #[test]
    #[ignore = "requires Node.js and global Pi npm installation"]
    fn pi_handshake_without_prompt() {
        let (tx, rx) = mpsc::channel();
        let client = PiClient::start(move |event| {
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
