use super::*;

#[test]
fn catalog_keeps_quantizations_and_ignores_other_tasks() {
    let data = json!({"version":"0.18.1","models":[{"task":"detection"},
    {"task":"recognition","name":"asr","type":"q8_0","files":[
        {"type":"q8_0","path":"a.gguf","fetched":false},
        {"type":"q4_k","path":"b.gguf","fetched":true}
    ]}]});
    let entries = pins(&data).unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].model.id, "asr");
    assert!(!entries[0].model.installed);
    assert_eq!(entries[1].model.id, "asr:q4_k");
    assert!(entries[1].model.installed);
}

#[test]
fn ready_checks_model_and_protocol_but_allows_runtime_metadata() {
    let model = json!({"name":"tts","task":"synthesis","sample_rate":24000,"weight_type":"Q8_0"});
    let mut msg = json!({"type":"ready","protocol":4,"version":"0.18.1","model":model});
    msg["model"]["device"] = json!("CPU");
    assert_eq!(ready(&msg, &model, Kind::Synthesis), Ok(24000));
    assert!(ready(&msg, &model, Kind::Recognition).is_err());
    for (key, value) in [("version", json!("0.18.0")), ("protocol", json!(3))] {
        let mut invalid = msg.clone();
        invalid[key] = value;
        assert!(ready(&invalid, &model, Kind::Synthesis).is_err());
    }
    msg["model"]["name"] = json!("other");
    assert!(ready(&msg, &model, Kind::Synthesis).is_err());
}

#[test]
#[ignore = "requires speech.cpp 0.18.1 and installed Qwen3 0.6B synthesis and recognition models"]
fn cancel_then_synthesize_and_transcribe() -> Result<(), String> {
    let mut worker = Worker::start("qwen3-tts-0.6b", Kind::Synthesis)?;
    let cancel = worker.cancellation_handle();
    let mut chunks = 0;
    let result = worker.synthesize_with_voice("こんにちは。", Some("ono_anna"), |_, _| {
        chunks += 1;
        cancel.cancel()
    });
    assert_eq!(chunks, 1);
    assert!(result.is_err());
    let mut audio = Vec::new();
    worker.synthesize("明日の東京は晴れです。", |rate, samples| {
        assert_eq!(rate, 24000);
        audio.extend_from_slice(samples)
    })?;
    drop(worker);
    let samples: Vec<_> = audio
        .as_chunks::<3>()
        .0
        .iter()
        .flat_map(|s| [s[0], s[1]])
        .collect();
    let text = Worker::start("qwen3-asr-0.6b", Kind::Recognition)?.recognize(&samples)?;
    assert!(text.contains("東京"), "{text}");
    Ok(())
}

#[test]
fn default_voice_prefers_ono_anna_then_first_then_none() {
    let with_ono = ["serena".into(), "ono_anna".into(), "ryan".into()];
    assert_eq!(default_voice(&with_ono), Some("ono_anna"));

    let without_ono = ["serena".into(), "ryan".into()];
    assert_eq!(default_voice(&without_ono), Some("serena"));

    assert_eq!(default_voice(&[]), None);
}

#[test]
fn cancellation_handle_tracks_active_and_cancelled_state() {
    #[derive(Clone)]
    struct SharedBuf(Arc<Mutex<Vec<u8>>>);
    impl Write for SharedBuf {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let written = Arc::new(Mutex::new(Vec::new()));
    let handle = CancellationHandle(Arc::new(Mutex::new(Input {
        pipe: Box::new(SharedBuf(written.clone())),
        active: Some("7".into()),
        cancelled: false,
    })));

    handle.cancel();
    {
        let mut input = handle.0.lock().unwrap();
        assert_eq!(input.active, None);
        assert!(input.cancelled);
        assert!(input.finish());
        assert!(!input.cancelled);
        assert!(!input.finish());
    }

    let sent = String::from_utf8(written.lock().unwrap().clone()).unwrap();
    let frame: Value = serde_json::from_str(sent.trim()).unwrap();
    assert_eq!(frame, json!({"type":"cancel","id":"7"}));

    // Late cancel after finish (active already cleared) does not emit a cancel frame.
    let len_before = written.lock().unwrap().len();
    handle.cancel();
    assert_eq!(written.lock().unwrap().len(), len_before);
    assert!(!handle.0.lock().unwrap().cancelled);
}
