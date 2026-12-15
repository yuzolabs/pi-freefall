use super::*;
use pi_freefall::{
    VoicePreferences,
    speech::{self, Kind, Model},
};
use std::thread::{self, JoinHandle};

const DOWNLOAD_ASR: usize = 111;
const DOWNLOAD_TTS: usize = 112;
const SAVE: usize = 113;
const TTS: usize = 114;

struct Choice {
    enabled: HWND,
    list: HWND,
    download: HWND,
    ids: Vec<String>,
}

fn send(hwnd: HWND, msg: u32, value: usize) -> isize {
    unsafe { SendMessageW(hwnd, msg, Some(WPARAM(value)), None).0 }
}

impl Choice {
    fn create(window: HWND, label: PCWSTR, y: i32, download: usize) -> Result<Self> {
        Ok(Self {
            enabled: control(
                window,
                w!("BUTTON"),
                label,
                0,
                WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
                [12, y, 90, 28],
            )?,
            list: control(
                window,
                w!("COMBOBOX"),
                w!(""),
                if download == DOWNLOAD_TTS { TTS } else { 0 },
                WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32),
                [105, y, 335, 280],
            )?,
            download: control(
                window,
                w!("BUTTON"),
                w!("ダウンロード"),
                download,
                WS_TABSTOP,
                [448, y, 120, 28],
            )?,
            ids: Vec::new(),
        })
    }

    fn populate(&mut self, models: &[Model], kind: Kind) {
        self.ids.clear();
        send(self.list, CB_RESETCONTENT, 0);
        for model in models.iter().filter(|m| m.kind == kind) {
            let suffix = if model.installed { " (取得済)" } else { "" };
            let label = HSTRING::from(format!("{}{suffix}", model.id));
            unsafe {
                SendMessageW(
                    self.list,
                    CB_ADDSTRING,
                    None,
                    Some(LPARAM(label.as_ptr() as isize)),
                );
            }
            self.ids.push(model.id.clone());
        }
    }

    fn restore(&self, id: &str, enabled: bool) {
        if let Some(index) = self.ids.iter().position(|s| s == id) {
            send(self.list, CB_SETCURSEL, index);
        }
        send(self.enabled, BM_SETCHECK, enabled as usize);
    }

    fn selected(&self) -> Option<String> {
        self.ids
            .get(send(self.list, CB_GETCURSEL, 0) as usize)
            .cloned()
    }
}

enum Update {
    Loaded(Vec<Model>, std::result::Result<VoicePreferences, String>),
    Downloaded(Vec<Model>, VoicePreferences),
    Saved(VoicePreferences),
}

pub(super) struct Settings {
    reply: HWND,
    toggle: HWND,
    open: bool,
    controls: Vec<HWND>,
    asr: Choice,
    tts: Choice,
    voice: HWND,
    status: HWND,
    saved: Option<VoicePreferences>,
    job: Option<JoinHandle<std::result::Result<Update, String>>>,
}

impl Settings {
    pub fn create(window: HWND, toggle: HWND, reply: HWND) -> Result<Self> {
        let asr = Choice::create(window, w!("音声認識"), 48, DOWNLOAD_ASR)?;
        let tts = Choice::create(window, w!("読み上げ"), 84, DOWNLOAD_TTS)?;
        let label = control(
            window,
            w!("STATIC"),
            w!("声名 (空欄で既定)"),
            0,
            Default::default(),
            [12, 125, 155, 24],
        )?;
        let voice = control(
            window,
            w!("EDIT"),
            w!(""),
            0,
            WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            [172, 120, 268, 26],
        )?;
        let save = control(
            window,
            w!("BUTTON"),
            w!("検証して保存"),
            SAVE,
            WS_TABSTOP,
            [448, 120, 120, 28],
        )?;
        let status = control(
            window,
            w!("STATIC"),
            w!(""),
            0,
            Default::default(),
            [12, 156, 556, 60],
        )?;
        let controls = vec![
            asr.enabled,
            asr.list,
            asr.download,
            tts.enabled,
            tts.list,
            tts.download,
            label,
            voice,
            save,
            status,
        ];
        let settings = Self {
            reply,
            toggle,
            open: false,
            controls,
            asr,
            tts,
            voice,
            status,
            saved: None,
            job: None,
        };
        settings.show();
        Ok(settings)
    }

    fn show(&self) {
        unsafe {
            for &hwnd in &self.controls {
                let _ = ShowWindow(hwnd, if self.open { SW_SHOW } else { SW_HIDE });
            }
            let _ = ShowWindow(self.reply, if self.open { SW_HIDE } else { SW_SHOW });
        }
        set_text(
            self.toggle,
            if self.open {
                "応答に戻る"
            } else {
                "音声設定"
            },
        );
    }

    fn refresh(&self) {
        for &hwnd in &self.controls {
            if hwnd != self.status {
                unsafe {
                    let _ = EnableWindow(hwnd, self.job.is_none() && self.saved.is_some());
                }
            }
        }
    }

    fn restore(&self, p: &VoicePreferences) {
        self.asr.restore(&p.asr_model, p.asr_enabled);
        self.tts.restore(&p.tts_model, p.tts_enabled);
        set_text(self.voice, p.voice.as_deref().unwrap_or(""));
    }

    fn draft(&self) -> Option<VoicePreferences> {
        let voice = unsafe {
            let mut buf = vec![0; GetWindowTextLengthW(self.voice) as usize + 1];
            let n = GetWindowTextW(self.voice, &mut buf);
            String::from_utf16_lossy(&buf[..n as usize])
                .trim()
                .to_owned()
        };
        Some(VoicePreferences {
            asr_model: self.asr.selected()?,
            tts_model: self.tts.selected()?,
            asr_enabled: send(self.asr.enabled, BM_GETCHECK, 0) == 1,
            tts_enabled: send(self.tts.enabled, BM_GETCHECK, 0) == 1,
            voice: (!voice.is_empty()).then_some(voice),
        })
    }

    pub fn close(&mut self) {
        if self.open {
            self.open = false;
            self.show();
        }
    }

    pub fn command(&mut self, raw: usize) -> bool {
        let id = raw & 0xFFFF;
        let code = (raw >> 16) & 0xFFFF;
        if id == SETTINGS && code == 0 {
            self.open = !self.open;
            self.show();
            if self.open && self.job.is_none() {
                set_text(self.status, "モデル一覧を確認中…");
                self.saved = None;
                self.job = Some(thread::spawn(|| {
                    let models = speech::catalog()?;
                    let loaded = VoicePreferences::load(&models);
                    Ok(Update::Loaded(models, loaded))
                }));
                self.refresh();
            }
            return true;
        }
        if !self.open || self.job.is_some() {
            return false;
        }
        if id == TTS && code == CBN_SELCHANGE as usize {
            set_text(self.voice, "");
            return true;
        }
        if code != 0 || !matches!(id, SAVE | DOWNLOAD_ASR | DOWNLOAD_TTS) {
            return false;
        }
        let Some(p) = self.draft() else {
            return true;
        };
        set_text(
            self.status,
            if id == SAVE {
                "モデルを検証中…"
            } else {
                "ダウンロード中…"
            },
        );
        self.job = Some(thread::spawn(move || {
            if id == SAVE {
                p.save()?;
                Ok(Update::Saved(p))
            } else {
                speech::pull(if id == DOWNLOAD_ASR {
                    &p.asr_model
                } else {
                    &p.tts_model
                })?;
                Ok(Update::Downloaded(speech::catalog()?, p))
            }
        }));
        self.refresh();
        true
    }

    pub fn poll(&mut self) -> Option<VoicePreferences> {
        if !self.job.as_ref().is_some_and(JoinHandle::is_finished) {
            return None;
        }
        let result = self
            .job
            .take()
            .unwrap()
            .join()
            .unwrap_or_else(|_| Err("音声設定の処理が停止しました".into()));
        let prefs = match result {
            Ok(Update::Loaded(models, loaded)) => {
                self.asr.populate(&models, Kind::Recognition);
                self.tts.populate(&models, Kind::Synthesis);
                let prefs = match loaded {
                    Ok(p) => {
                        set_text(
                            self.status,
                            "未取得のモデルはダウンロードしてから有効にしてください。",
                        );
                        p
                    }
                    Err(error) => {
                        set_text(self.status, &error);
                        VoicePreferences::default()
                    }
                };
                self.saved = Some(prefs.clone());
                self.restore(&prefs);
                Some(prefs)
            }
            Ok(Update::Downloaded(models, p)) => {
                self.asr.populate(&models, Kind::Recognition);
                self.tts.populate(&models, Kind::Synthesis);
                self.restore(&p);
                set_text(
                    self.status,
                    "取得しました。設定を適用するには保存してください。",
                );
                None
            }
            Ok(Update::Saved(p)) => {
                self.saved = Some(p.clone());
                set_text(self.status, "保存しました");
                Some(p)
            }
            Err(error) => {
                set_text(self.status, &error);
                None
            }
        };
        self.refresh();
        prefs
    }
}
