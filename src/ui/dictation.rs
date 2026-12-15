use pi_freefall::{
    capture,
    speech::{Kind, Worker},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender, SyncSender, TryRecvError},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

#[derive(Default)]
struct Signals {
    released: AtomicBool,
    cancelled: AtomicBool,
}

struct Job {
    model: String,
    signals: Arc<Signals>,
    result: SyncSender<Result<String, String>>,
}

enum Message {
    Transcribe(Job),
    Configure(Option<String>),
}

struct Pending {
    signals: Arc<Signals>,
    result: Receiver<Result<String, String>>,
}

pub(super) struct Dictation {
    tx: Option<Sender<Message>>,
    active_model: Option<String>,
    pending: Option<Pending>,
    worker: Option<JoinHandle<()>>,
}

impl Dictation {
    pub fn start() -> Self {
        Self::start_with(transcribe)
    }

    fn start_with(
        run: impl Fn(&Job, &Option<String>, &mut Option<(String, Worker)>) -> Result<String, String>
        + Send
        + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<Message>();
        let worker = thread::spawn(move || {
            let mut active_model: Option<String> = None;
            let mut cache: Option<(String, Worker)> = None;
            while let Ok(message) = rx.recv() {
                match message {
                    Message::Configure(next) => {
                        active_model = next;
                        if cache.as_ref().map(|(id, _)| id) != active_model.as_ref() {
                            cache = None;
                        }
                    }
                    Message::Transcribe(job) => {
                        let result = run(&job, &active_model, &mut cache);
                        let _ = job.result.send(result);
                    }
                }
            }
        });
        Self {
            tx: Some(tx),
            active_model: None,
            pending: None,
            worker: Some(worker),
        }
    }

    pub fn configure(&mut self, active_model: Option<String>) {
        if self.active_model == active_model {
            return;
        }
        self.active_model = active_model.clone();
        self.cancel();
        if let Some(tx) = &self.tx {
            let _ = tx.send(Message::Configure(active_model));
        }
    }

    pub fn active(&self) -> bool {
        self.pending.is_some()
    }

    pub fn recording(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|p| !p.signals.released.load(Ordering::Acquire))
    }

    pub fn begin(&mut self, model: String) -> bool {
        if self.active() {
            return false;
        }
        let Some(tx) = &self.tx else {
            return false;
        };
        let signals = Arc::new(Signals::default());
        let (result, rx) = mpsc::sync_channel(1);
        let job = Job {
            model,
            signals: signals.clone(),
            result,
        };
        if tx.send(Message::Transcribe(job)).is_err() {
            return false;
        }
        self.pending = Some(Pending {
            signals,
            result: rx,
        });
        true
    }

    pub fn release(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|p| !p.signals.released.swap(true, Ordering::AcqRel))
    }

    pub fn cancel(&mut self) {
        if let Some(p) = self.pending.take() {
            p.signals.cancelled.store(true, Ordering::Release);
            p.signals.released.store(true, Ordering::Release);
        }
    }

    pub fn poll(&mut self) -> Option<Result<String, String>> {
        let pending = self.pending.as_ref()?;
        let result = match pending.result.try_recv() {
            Ok(value) => value,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("音声認識が終了しました".into()),
        };
        self.pending = None;
        Some(result)
    }

    pub fn shutdown(self) {
        drop(self);
    }
}

impl Drop for Dictation {
    fn drop(&mut self) {
        self.cancel();
        drop(self.tx.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn transcribe(
    job: &Job,
    active_model: &Option<String>,
    cache: &mut Option<(String, Worker)>,
) -> Result<String, String> {
    let check = || {
        if job.signals.cancelled.load(Ordering::Acquire)
            || active_model.as_ref() != Some(&job.model)
        {
            return Err(String::from("音声入力を取り消しました"));
        }
        Ok(())
    };
    check()?;
    let samples = capture::record(&job.signals.released)?;
    check()?;
    if samples.is_empty() {
        return Ok(String::new());
    }
    if cache.as_ref().map(|(id, _)| id) != Some(&job.model) {
        *cache = None;
        *cache = Some((
            job.model.clone(),
            Worker::start(&job.model, Kind::Recognition)?,
        ));
    }
    check()?;
    let (_, worker) = cache.as_mut().unwrap();
    let handle = worker.cancellation_handle();
    let result = thread::scope(|scope| {
        let (done, wait) = mpsc::channel::<()>();
        scope.spawn(move || {
            while wait.recv_timeout(Duration::from_millis(20))
                == Err(mpsc::RecvTimeoutError::Timeout)
            {
                if job.signals.cancelled.load(Ordering::Acquire) {
                    handle.cancel();
                }
            }
        });
        let result = worker.recognize(&samples);
        drop(done);
        result
    });
    if result.is_err()
        && !(job.signals.cancelled.load(Ordering::Acquire)
            && result
                .as_ref()
                .is_err_and(|err| err == "speech.cpp request cancelled"))
    {
        *cache = None;
    }
    check()?;
    result
}

pub(super) fn voice_prompt(text: &str) -> Option<&str> {
    let prompt = text.trim();
    (!prompt.is_empty() && !prompt.starts_with('/') && !prompt.contains('\0')).then_some(prompt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_japanese_text_but_not_commands_or_empty_transcripts() {
        assert_eq!(voice_prompt("　こんにちは。\n"), Some("こんにちは。"));
        for text in ["", "　\n", " /quit", "\n/new", "a\0b"] {
            assert_eq!(voice_prompt(text), None);
        }
    }

    #[test]
    fn recording_transitions_and_configure_none_cancel_active_job() {
        let (started_tx, started_rx) = mpsc::channel();
        let mut dictation = Dictation::start_with(move |job, active_model, _| {
            let _ = started_tx.send((job.model.clone(), active_model.clone()));
            while !job.signals.released.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(5));
            }
            if job.signals.cancelled.load(Ordering::Acquire) {
                return Err("音声入力を取り消しました".into());
            }
            Ok("こんにちは".into())
        });

        assert!(!dictation.active());
        assert!(!dictation.recording());

        dictation.configure(Some("qwen3-asr-0.6b".into()));
        assert!(dictation.begin("qwen3-asr-0.6b".into()));
        assert!(!dictation.begin("qwen3-asr-0.6b".into()));
        assert!(dictation.active());
        assert!(dictation.recording());
        assert_eq!(
            started_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            ("qwen3-asr-0.6b".into(), Some("qwen3-asr-0.6b".into()))
        );

        assert!(dictation.release());
        assert!(!dictation.release());
        assert!(dictation.active());
        assert!(!dictation.recording());

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let outcome = loop {
            if let Some(outcome) = dictation.poll() {
                break outcome;
            }
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(outcome, Ok("こんにちは".into()));
        assert!(!dictation.active());
        assert!(!dictation.recording());

        assert!(dictation.begin("qwen3-asr-0.6b".into()));
        assert!(dictation.recording());
        let _ = started_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        dictation.configure(Some("qwen3-asr-0.6b".into()));
        assert!(dictation.active());
        assert!(dictation.recording());

        dictation.configure(None);
        assert!(!dictation.active());
        assert!(!dictation.recording());
        assert!(dictation.poll().is_none());

        dictation.configure(Some("qwen3-asr-0.6b".into()));
        assert!(dictation.begin("qwen3-asr-0.6b".into()));
        assert!(dictation.recording());
        let _ = started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        dictation.cancel();
        assert!(!dictation.active());
        assert!(!dictation.recording());

        dictation.shutdown();
    }
}
