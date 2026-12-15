use pi_freefall::{
    playback::Playback,
    speech::{CancellationHandle, Kind, Worker},
};
use std::{
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    thread::JoinHandle,
};

type Outcome = Result<(), String>;

#[derive(Default)]
struct Cancellation {
    stopped: AtomicBool,
    worker: OnceLock<CancellationHandle>,
}

struct Request {
    model: String,
    voice: Option<String>,
    text: String,
    cancel: Arc<Cancellation>,
    reply: Sender<Outcome>,
}

enum Message {
    Speak(Request),
    Evict,
}

struct Active {
    cancel: Arc<Cancellation>,
    result: Receiver<Outcome>,
}

pub struct Narrator {
    requests: Option<Sender<Message>>,
    active: Option<Active>,
    worker: Option<JoinHandle<()>>,
}

impl Default for Narrator {
    fn default() -> Self {
        Self::start_with(narrate)
    }
}

impl Narrator {
    fn start_with<C: Send + 'static>(
        mut run: impl FnMut(&Request, &mut Option<C>) -> Outcome + Send + 'static,
    ) -> Self {
        let (requests, queue) = mpsc::channel::<Message>();
        let worker = std::thread::spawn(move || {
            let mut cached: Option<C> = None;
            for message in queue {
                match message {
                    Message::Evict => {
                        cached = None;
                    }
                    Message::Speak(request) => {
                        if request.cancel.stopped.load(Ordering::Acquire) {
                            continue;
                        }
                        let result = apply_outcome(
                            run(&request, &mut cached),
                            request.cancel.stopped.load(Ordering::Acquire),
                            &mut cached,
                        );
                        let _ = request.reply.send(result);
                    }
                }
            }
        });
        Self {
            requests: Some(requests),
            active: None,
            worker: Some(worker),
        }
    }

    pub fn speak(&mut self, model: &str, voice: Option<&str>, text: &str) {
        self.stop();
        let (reply, result) = mpsc::channel();
        let cancel = Arc::new(Cancellation::default());
        self.active = Some(Active {
            cancel: cancel.clone(),
            result,
        });
        let text = without_code_blocks(text);
        if text.is_empty() {
            let _ = reply.send(Ok(()));
            return;
        }
        let Some(requests) = &self.requests else {
            let _ = reply.send(Err("Narration thread exited".into()));
            return;
        };
        let _ = requests.send(Message::Speak(Request {
            model: model.into(),
            voice: voice.map(str::to_owned),
            text,
            cancel,
            reply,
        }));
    }

    pub fn stop(&mut self) {
        if let Some(active) = self.active.take() {
            active.cancel.stopped.store(true, Ordering::Release);
            if let Some(worker) = active.cancel.worker.get() {
                worker.cancel();
            }
        }
    }

    pub fn evict(&mut self) {
        self.stop();
        if let Some(requests) = &self.requests {
            let _ = requests.send(Message::Evict);
        }
    }

    pub fn poll(&mut self) -> Option<Outcome> {
        let result = match self.active.as_ref()?.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("Narration thread exited".into()),
        };
        self.active = None;
        Some(result)
    }

    pub fn shutdown(self) {
        drop(self);
    }
}

impl Drop for Narrator {
    fn drop(&mut self) {
        self.stop();
        drop(self.requests.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn apply_outcome<C>(result: Outcome, stopped: bool, cached: &mut Option<C>) -> Outcome {
    if stopped
        && result
            .as_ref()
            .is_err_and(|err| err == "speech.cpp request cancelled")
    {
        return Ok(());
    }
    if result.is_err() {
        *cached = None;
    }
    result
}

fn narrate(request: &Request, cached: &mut Option<(String, Worker)>) -> Outcome {
    if cached
        .as_ref()
        .is_some_and(|(model, _)| model != &request.model)
    {
        *cached = None;
    }
    let (_, worker) = match cached {
        Some(entry) => entry,
        None => cached.insert((
            request.model.clone(),
            Worker::start(&request.model, Kind::Synthesis)?,
        )),
    };
    let stop = &request.cancel.stopped;
    let handle = request
        .cancel
        .worker
        .get_or_init(|| worker.cancellation_handle());
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    let mut playback = None;
    let mut write_result = Ok(());
    let mut emit = |rate, pcm: &[i16]| {
        if stop.load(Ordering::Acquire) {
            handle.cancel();
            return;
        }
        if write_result.is_err() {
            return;
        }
        let stream = playback.get_or_insert_with(|| Playback::new(rate));
        write_result = match stream {
            Ok(output) => output.write(pcm, stop),
            Err(error) => Err(error.clone()),
        };
        if write_result.is_err() {
            handle.cancel();
        }
    };
    let synthesis = match request.voice.as_deref() {
        Some(voice) => worker.synthesize_with_voice(&request.text, Some(voice), &mut emit),
        None => worker.synthesize(&request.text, &mut emit),
    };
    write_result?;
    synthesis?;
    if let Some(Ok(mut output)) = playback {
        output.finish(stop)?;
    }
    Ok(())
}

fn without_code_blocks(text: &str) -> String {
    let mut fence: Option<&str> = None;
    let mut prose = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(open) = fence {
            if trimmed.starts_with(open) && trimmed.trim_start_matches(&open[..1]).is_empty() {
                fence = None;
            }
        } else if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let length = trimmed.len() - trimmed.trim_start_matches(&trimmed[..1]).len();
            fence = Some(&trimmed[..length]);
        } else if !trimmed.is_empty() {
            prose.push(trimmed);
        }
    }
    prose.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, Instant};

    #[test]
    fn sends_only_prose_and_ignores_stale_results() {
        let (requests, queue) = mpsc::channel();
        let mut narrator = Narrator {
            requests: Some(requests),
            active: None,
            worker: None,
        };
        narrator.speak(
            "a",
            None,
            "before\n````rs\n```\nsecret\n````\nafter\n~~~\nhidden",
        );
        let Message::Speak(first) = queue.recv().unwrap() else {
            panic!("expected speak message");
        };
        assert_eq!(first.text, "before\nafter");
        narrator.speak("b", Some("voice"), "next");
        let Message::Speak(next) = queue.recv().unwrap() else {
            panic!("expected speak message");
        };
        assert_eq!(next.voice.as_deref(), Some("voice"));
        assert!(first.cancel.stopped.load(Ordering::Acquire));
        let _ = first.reply.send(Err("stale".into()));
        assert_eq!(narrator.poll(), None);
        next.reply.send(Ok(())).unwrap();
        assert_eq!(narrator.poll(), Some(Ok(())));
        assert_eq!(narrator.poll(), None);
    }

    #[test]
    fn code_only_completes_without_synthesis_and_stop_discards_completion() {
        let (requests, queue) = mpsc::channel();
        let mut narrator = Narrator {
            requests: Some(requests),
            active: None,
            worker: None,
        };
        narrator.speak("a", None, "  ~~~rust\nexample\n~~~~");
        assert!(queue.try_recv().is_err());
        assert_eq!(narrator.poll(), Some(Ok(())));
        narrator.speak("a", None, "text");
        let Message::Speak(request) = queue.recv().unwrap() else {
            panic!("expected speak message");
        };
        request.reply.send(Ok(())).unwrap();
        narrator.stop();
        assert_eq!(narrator.poll(), None);
    }

    #[test]
    fn evict_stops_active_request_and_queues_evict_message() {
        let (requests, queue) = mpsc::channel();
        let mut narrator = Narrator {
            requests: Some(requests),
            active: None,
            worker: None,
        };
        narrator.speak("a", None, "hello");
        let Message::Speak(request) = queue.recv().unwrap() else {
            panic!("expected speak message");
        };
        narrator.evict();
        assert!(request.cancel.stopped.load(Ordering::Acquire));
        assert!(matches!(queue.recv().unwrap(), Message::Evict));
        assert_eq!(narrator.poll(), None);
    }

    struct DropCounter(Arc<AtomicUsize>);
    impl Drop for DropCounter {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::AcqRel);
        }
    }

    fn wait_poll(narrator: &mut Narrator) -> Outcome {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(outcome) = narrator.poll() {
                return outcome;
            }
            assert!(Instant::now() < deadline, "timed out waiting for narrator");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn cancellation_preserves_cache_while_worker_error_and_evict_drop_it() {
        let drops = Arc::new(AtomicUsize::new(0));
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<Outcome>();
        let drops_clone = drops.clone();

        let mut narrator = Narrator::start_with::<DropCounter>(move |_, cached| {
            let existed = cached.is_some();
            if cached.is_none() {
                *cached = Some(DropCounter(drops_clone.clone()));
            }
            let _ = started_tx.send(existed);
            release_rx.recv().unwrap()
        });

        // First request creates cache, then user stops and worker returns clean cancellation.
        narrator.speak("m", None, "one");
        assert!(!started_rx.recv_timeout(Duration::from_secs(2)).unwrap());
        narrator.stop();
        release_tx
            .send(Err("speech.cpp request cancelled".into()))
            .unwrap();

        // Next request should reuse the cached entry (drops == 0).
        narrator.speak("m", None, "two");
        assert!(started_rx.recv_timeout(Duration::from_secs(2)).unwrap());
        assert_eq!(drops.load(Ordering::Acquire), 0);
        release_tx.send(Ok(())).unwrap();
        assert_eq!(wait_poll(&mut narrator), Ok(()));

        // Genuine error while stopped still evicts cache.
        narrator.speak("m", None, "three");
        assert!(started_rx.recv_timeout(Duration::from_secs(2)).unwrap());
        narrator.stop();
        release_tx.send(Err("worker crashed".into())).unwrap();

        narrator.speak("m", None, "four");
        assert!(!started_rx.recv_timeout(Duration::from_secs(2)).unwrap());
        assert_eq!(drops.load(Ordering::Acquire), 1);
        release_tx.send(Ok(())).unwrap();
        assert_eq!(wait_poll(&mut narrator), Ok(()));

        // evict() drops the cached worker immediately on the worker thread.
        narrator.evict();
        narrator.speak("m", None, "five");
        assert!(!started_rx.recv_timeout(Duration::from_secs(2)).unwrap());
        assert_eq!(drops.load(Ordering::Acquire), 2);
        release_tx.send(Ok(())).unwrap();
        assert_eq!(wait_poll(&mut narrator), Ok(()));

        // shutdown() joins the worker thread and drops the cached worker before returning.
        narrator.shutdown();
        assert_eq!(drops.load(Ordering::Acquire), 3);
    }

    #[test]
    fn unexpected_cancellation_without_stop_evicts_cache_and_reports_error() {
        let drops = Arc::new(AtomicUsize::new(0));
        let drops_clone = drops.clone();
        let mut narrator = Narrator::start_with::<DropCounter>(move |_, cached| {
            *cached = Some(DropCounter(drops_clone.clone()));
            Err("speech.cpp request cancelled".into())
        });

        narrator.speak("m", None, "hello");
        assert_eq!(
            wait_poll(&mut narrator),
            Err("speech.cpp request cancelled".into())
        );
        narrator.shutdown();
        assert_eq!(drops.load(Ordering::Acquire), 1);
    }
}
