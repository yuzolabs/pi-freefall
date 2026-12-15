use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdout, Command, Stdio},
    sync::{Arc, Mutex},
};

const VERSION: &str = "0.18.1";

#[cfg(test)]
#[path = "speech/tests.rs"]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Recognition,
    Synthesis,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    pub id: String,
    pub kind: Kind,
    pub installed: bool,
}

struct Pin {
    model: Model,
    path: String,
}

fn speech_executable() -> PathBuf {
    let candidates = [
        std::env::var_os("SPEECH_EXECUTABLE")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from),
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join("speech.exe"))),
        std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(|d| PathBuf::from(d).join("PiFreefall/bin/speech.exe")),
    ];
    candidates
        .into_iter()
        .flatten()
        .find(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from("speech"))
}

fn speech() -> Command {
    let mut command = Command::new(speech_executable());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command.stdin(Stdio::null());
    command
}

fn failure(e: impl std::fmt::Display) -> String {
    format!("speech.cpp: {e}")
}

fn output(args: &[&str]) -> Result<Vec<u8>, String> {
    let result = speech().args(args).output().map_err(failure)?;
    if !result.status.success() {
        return Err(failure(String::from_utf8_lossy(&result.stderr).trim()));
    }
    Ok(result.stdout)
}

fn string<'a>(v: &'a Value, key: &str) -> Result<&'a str, String> {
    v[key]
        .as_str()
        .ok_or_else(|| format!("Invalid speech.cpp field: {key}"))
}

fn pins(data: &Value) -> Result<Vec<Pin>, String> {
    if data["version"] != VERSION {
        return Err(format!("Expected speech.cpp {VERSION}"));
    }
    let mut pins = Vec::new();
    for entry in data["models"]
        .as_array()
        .ok_or("Missing speech.cpp models")?
    {
        let kind = match string(entry, "task")? {
            "recognition" => Kind::Recognition,
            "synthesis" => Kind::Synthesis,
            _ => continue,
        };
        let name = string(entry, "name")?;
        for file in entry["files"]
            .as_array()
            .ok_or("Missing speech.cpp files")?
        {
            let weight = string(file, "type")?;
            let id = if weight == string(entry, "type")? {
                name.to_owned()
            } else {
                format!("{name}:{weight}")
            };
            pins.push(Pin {
                model: Model {
                    id,
                    kind,
                    installed: file["fetched"].as_bool().ok_or("Missing fetched flag")?,
                },
                path: string(file, "path")?.into(),
            });
        }
    }
    Ok(pins)
}

fn list() -> Result<Vec<Pin>, String> {
    pins(&serde_json::from_slice(&output(&["models", "--json"])?).map_err(failure)?)
}

fn select(id: &str) -> Result<Pin, String> {
    list()?
        .into_iter()
        .find(|pin| pin.model.id == id)
        .ok_or_else(|| format!("Unknown speech.cpp model: {id}"))
}

pub fn catalog() -> Result<Vec<Model>, String> {
    Ok(list()?.into_iter().map(|pin| pin.model).collect())
}

pub fn pull(id: &str) -> Result<(), String> {
    let pin = select(id)?;
    output(&["pull", &pin.model.id])?;
    Ok(())
}

struct Input {
    pipe: Box<dyn Write + Send>,
    active: Option<String>,
    cancelled: bool,
}

impl Input {
    fn send(&mut self, message: Value) -> Result<(), String> {
        writeln!(self.pipe, "{message}").map_err(failure)
    }

    fn finish(&mut self) -> bool {
        self.active = None;
        std::mem::replace(&mut self.cancelled, false)
    }
}

#[derive(Clone)]
pub struct CancellationHandle(Arc<Mutex<Input>>);

impl CancellationHandle {
    pub fn cancel(&self) {
        let mut input = self.0.lock().unwrap();
        if let Some(id) = input.active.take() {
            input.cancelled = true;
            let _ = input.send(json!({"type":"cancel","id":id}));
        }
    }
}

pub struct Worker {
    child: Child,
    input: CancellationHandle,
    reader: BufReader<ChildStdout>,
    kind: Kind,
    rate: u32,
    next_id: u64,
    voices: Vec<String>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn ready(message: &Value, expected: &Value, kind: Kind) -> Result<u32, String> {
    let task = match kind {
        Kind::Recognition => "recognition",
        Kind::Synthesis => "synthesis",
    };
    if message["type"] != "ready" || message["protocol"] != 4 || message["version"] != VERSION {
        return Err(format!("Expected speech.cpp {VERSION} worker protocol 4"));
    }
    let actual = &message["model"];
    if actual["task"] != task
        || !expected["name"].is_string()
        || [
            "name",
            "weight_type",
            "architecture",
            "sample_rate",
            "file_bytes",
        ]
        .iter()
        .any(|&key| actual[key] != expected[key])
    {
        return Err("Unexpected speech.cpp worker model".into());
    }
    expected["sample_rate"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n > 0)
        .ok_or_else(|| "Invalid speech.cpp sample rate".into())
}

impl Worker {
    pub fn start(id: &str, kind: Kind) -> Result<Self, String> {
        let pin = select(id)?;
        if pin.model.kind != kind
            || !pin.model.installed
            || !pin.path.ends_with(".gguf")
            || !std::path::Path::new(&pin.path).is_file()
        {
            return Err(format!("No installed {kind:?} model: {id}"));
        }
        // A catalog name would let speech fetch a missing model automatically.
        let expected: Value =
            serde_json::from_slice(&output(&["info", &pin.path, "--json"])?).map_err(failure)?;
        let device = std::env::var("SPEECH_DEVICE")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| "cpu".into());
        let mut child = speech()
            .args(["worker", &pin.path, "--device", &device, "--no-warmup"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(failure)?;
        let mut worker = Self {
            reader: BufReader::new(child.stdout.take().unwrap()),
            input: CancellationHandle(Arc::new(Mutex::new(Input {
                pipe: Box::new(child.stdin.take().unwrap()),
                active: None,
                cancelled: false,
            }))),
            child,
            kind,
            rate: 0,
            next_id: 0,
            voices: expected["voices"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v["name"].as_str().map(String::from))
                .collect(),
        };
        worker.rate = ready(&worker.read()?, &expected, kind)?;
        Ok(worker)
    }

    pub fn voices(&self) -> &[String] {
        &self.voices
    }

    pub fn cancellation_handle(&self) -> CancellationHandle {
        self.input.clone()
    }

    fn read(&mut self) -> Result<Value, String> {
        let mut line = String::new();
        if self.reader.read_line(&mut line).map_err(failure)? == 0 {
            return Err("speech.cpp worker exited".into());
        }
        let message: Value = serde_json::from_str(&line).map_err(failure)?;
        if matches!(message["type"].as_str(), Some("fatal" | "error")) {
            return Err(failure(string(&message["error"], "message")?));
        }
        Ok(message)
    }

    pub fn recognize(&mut self, samples: &[i16]) -> Result<String, String> {
        if self.kind != Kind::Recognition || samples.is_empty() {
            return Err("Expected recognition worker and nonempty audio".into());
        }
        let end = self.request(
            Some(samples),
            json!({"type":"transcribe","sample_rate":16000}),
            |_, _| {},
        )?;
        Ok(string(&end, "text")?.into())
    }

    pub fn synthesize(&mut self, text: &str, emit: impl FnMut(u32, &[i16])) -> Result<(), String> {
        let voice = default_voice(&self.voices).map(str::to_owned);
        self.synthesize_with_voice(text, voice.as_deref(), emit)
    }

    pub fn synthesize_with_voice(
        &mut self,
        text: &str,
        voice: Option<&str>,
        emit: impl FnMut(u32, &[i16]),
    ) -> Result<(), String> {
        if self.kind != Kind::Synthesis {
            return Err("Expected synthesis worker".into());
        }
        let mut message = json!({"type":"synthesize","text":text});
        if let Some(voice) = voice {
            message["voice"] = voice.into();
        }
        self.request(None, message, emit)?;
        Ok(())
    }

    fn request(
        &mut self,
        audio: Option<&[i16]>,
        mut message: Value,
        mut emit: impl FnMut(u32, &[i16]),
    ) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id.to_string();
        message["id"] = json!(id);
        {
            let mut input = self.input.0.lock().unwrap();
            input.active = Some(id.clone());
            input.cancelled = false;
            let write_result = (|| -> Result<(), String> {
                if let Some(samples) = audio {
                    for (seq, chunk) in samples.chunks(16000).enumerate() {
                        let bytes: Vec<_> = chunk.iter().flat_map(|s| s.to_le_bytes()).collect();
                        input.send(
                            json!({"type":"chunk","id":id,"seq":seq,"pcm":STANDARD.encode(bytes)}),
                        )?;
                    }
                }
                input.send(message)
            })();
            if let Err(err) = write_result {
                input.finish();
                return Err(err);
            }
        }
        let result = self.receive(&id, &mut emit);
        self.input.0.lock().unwrap().finish();
        result
    }

    fn receive(&mut self, id: &str, emit: &mut impl FnMut(u32, &[i16])) -> Result<Value, String> {
        let mut seq = 0u64;
        let mut samples = 0u64;
        loop {
            let msg = self.read()?;
            if msg["id"] != id {
                return Err("Unexpected speech.cpp request id".into());
            }
            match string(&msg, "type")? {
                "progress" => continue,
                "chunk" if self.kind == Kind::Synthesis && msg["seq"] == seq => {
                    let bytes = STANDARD.decode(string(&msg, "pcm")?).map_err(failure)?;
                    let (pairs, remainder) = bytes.as_chunks::<2>();
                    if !remainder.is_empty() {
                        return Err("Incomplete PCM sample".into());
                    }
                    let pcm: Vec<_> = pairs.iter().copied().map(i16::from_le_bytes).collect();
                    seq += 1;
                    samples += pcm.len() as u64;
                    if !self.input.0.lock().unwrap().cancelled {
                        emit(self.rate, &pcm);
                    }
                }
                "end" => {
                    let was_cancelled = self.input.0.lock().unwrap().finish();
                    if was_cancelled {
                        return Err("speech.cpp request cancelled".into());
                    }
                    if msg["stop"] != "complete" {
                        return Err(format!("speech.cpp stopped: {}", msg["stop"]));
                    }
                    if self.kind == Kind::Synthesis && msg["samples"] != samples {
                        return Err("Incomplete speech.cpp audio".into());
                    }
                    return Ok(msg);
                }
                "cancelled" => {
                    self.input.0.lock().unwrap().finish();
                    return Err("speech.cpp request cancelled".into());
                }
                _ => return Err("Unexpected speech.cpp worker response".into()),
            }
        }
    }
}

fn default_voice(voices: &[String]) -> Option<&str> {
    voices
        .iter()
        .find(|v| v.as_str() == "ono_anna")
        .or_else(|| voices.first())
        .map(String::as_str)
}
