mod app_notes;
mod browser_shortcuts;
mod routines;
mod settings;

use super::{
    dictation, narrator,
    session::{Command, Session},
    *,
};
use pi_freefall::{
    VoicePreferences,
    pi::{Mode, PiEvent},
};
use std::collections::VecDeque;
use windows::{
    Win32::UI::Controls::*,
    core::{HSTRING, PCWSTR},
};

const CANCEL: usize = IDCANCEL.0 as usize;
const SETTINGS: usize = 110;

#[derive(Debug, PartialEq, Eq)]
enum Phase {
    Connecting,
    Ready,
    Running,
    Confirm {
        current: (String, String),
        queued: VecDeque<(String, String)>,
    },
    Offline,
}

#[derive(Debug, PartialEq, Eq)]
enum SessionOp {
    Prompt(String),
    Confirm(String, bool),
    Stop,
    Restart(Mode),
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Effects {
    status: Option<String>,
    window_title: Option<String>,
    clear_input: bool,
    clear_reply: bool,
    append_reply: Option<String>,
    speak_finished: bool,
    stop_narrator: bool,
    refresh: bool,
    show_panel: bool,
    focus_deny: bool,
    hide_panel: bool,
}

enum NoteScope {
    None,
    Pending(String),
    Active,
}

struct State {
    reply_buffer: String,
    notes: NoteScope,
    phase: Phase,
    mode: Mode,
}

impl State {
    fn new() -> Self {
        Self {
            phase: Phase::Connecting,
            notes: NoteScope::None,
            mode: Mode::Guide,
            reply_buffer: String::new(),
        }
    }

    fn restart(&mut self, run: &mut impl FnMut(SessionOp) -> bool, mode_changed: bool) -> Effects {
        self.notes = NoteScope::None;
        let window_title = mode_changed.then(|| format!("Pi Freefall [{}]", self.mode.label()));
        if run(SessionOp::Restart(self.mode)) {
            self.phase = Phase::Connecting;
            Effects {
                status: Some("再接続中…".into()),
                window_title,
                stop_narrator: true,
                refresh: true,
                ..Default::default()
            }
        } else {
            self.phase = Phase::Offline;
            Effects {
                status: Some("接続が切れました".into()),
                window_title,
                stop_narrator: true,
                refresh: true,
                ..Default::default()
            }
        }
    }

    fn send_prompt(
        &mut self,
        text: String,
        typed: bool,
        run: &mut impl FnMut(SessionOp) -> bool,
    ) -> Effects {
        let text = match routines::resolve(&text, typed) {
            Some(Ok(routines::Outcome::Prompt(prompt))) => prompt,
            Some(Ok(routines::Outcome::Local(reply))) => {
                return Effects {
                    clear_input: true,
                    clear_reply: true,
                    append_reply: Some(reply),
                    status: Some("ルーチン管理（ローカル）".into()),
                    ..Default::default()
                };
            }
            Some(Err(error)) => {
                return Effects {
                    status: Some(error.into()),
                    ..Default::default()
                };
            }
            None if text.trim_start().starts_with('/') => {
                return Effects {
                    status: Some("スラッシュコマンドは無効です".into()),
                    ..Default::default()
                };
            }
            None => text,
        };
        if let Some(reply) = browser_shortcuts::guidance(self.mode, &text) {
            self.reply_buffer.clone_from(&reply);
            return Effects {
                status: Some("ブラウザ操作の案内（未実行）".into()),
                clear_input: typed,
                clear_reply: true,
                append_reply: Some(reply),
                stop_narrator: true,
                speak_finished: true,
                ..Default::default()
            };
        }
        if run(SessionOp::Prompt(text)) {
            self.reply_buffer.clear();
            self.phase = Phase::Running;
            Effects {
                status: Some("送信中…".into()),
                clear_input: typed,
                clear_reply: true,
                stop_narrator: true,
                refresh: true,
                ..Default::default()
            }
        } else {
            self.phase = Phase::Offline;
            Effects {
                status: Some("接続が切れました".into()),
                stop_narrator: true,
                refresh: true,
                ..Default::default()
            }
        }
    }

    fn submit_voice_prompt(
        &mut self,
        raw: &str,
        mut run: impl FnMut(SessionOp) -> bool,
    ) -> Effects {
        if !matches!(self.phase, Phase::Ready) {
            return Effects::default();
        }
        let Some(prompt) = dictation::voice_prompt(raw) else {
            return Effects {
                status: Some("空またはコマンドの音声入力を無視しました".into()),
                ..Default::default()
            };
        };
        self.send_prompt(prompt.to_owned(), false, &mut run)
    }

    fn on_event(&mut self, event: PiEvent, mut run: impl FnMut(SessionOp) -> bool) -> Effects {
        if matches!(self.phase, Phase::Offline) {
            return Effects::default();
        }
        if matches!(event, PiEvent::Error(_) | PiEvent::Disconnected) {
            self.notes = NoteScope::None;
        }
        match (&mut self.phase, event) {
            (Phase::Connecting, PiEvent::Ready)
                if let NoteScope::Pending(prompt) = &mut self.notes =>
            {
                let prompt = std::mem::take(prompt);
                self.notes = NoteScope::Active;
                self.send_prompt(prompt, false, &mut run)
            }
            (Phase::Running, PiEvent::Finished) if matches!(self.notes, NoteScope::Active) => {
                let mut effects = self.restart(&mut run, false);
                effects.speak_finished = !self.reply_buffer.trim().is_empty();
                if !effects.speak_finished {
                    effects.append_reply = Some("Pi の応答が空でした。再送信はしていません".into());
                }
                effects
            }
            (_, PiEvent::Disconnected) => {
                self.phase = Phase::Offline;
                run(SessionOp::Stop);
                Effects {
                    status: Some("接続が切れました".into()),
                    stop_narrator: true,
                    refresh: true,
                    ..Default::default()
                }
            }
            (_, PiEvent::Error(error)) => {
                self.phase = Phase::Offline;
                run(SessionOp::Stop);
                Effects {
                    status: Some(error),
                    stop_narrator: true,
                    refresh: true,
                    ..Default::default()
                }
            }
            (Phase::Connecting, PiEvent::Ready) | (Phase::Running, PiEvent::Finished) => {
                let finished = matches!(self.phase, Phase::Running);
                let empty_reply = finished && self.reply_buffer.trim().is_empty();
                self.phase = Phase::Ready;
                Effects {
                    status: Some(if empty_reply {
                        "Pi の応答が空でした。再送信はしていません".into()
                    } else {
                        "送信できます".into()
                    }),
                    speak_finished: finished && !empty_reply,
                    refresh: true,
                    ..Default::default()
                }
            }
            (Phase::Running, PiEvent::Started) => Effects {
                status: Some("応答中…".into()),
                ..Default::default()
            },
            (Phase::Running, PiEvent::Tool(tool)) => Effects {
                status: Some(tool),
                ..Default::default()
            },
            (Phase::Running, PiEvent::Text(text)) => {
                self.reply_buffer.push_str(&text);
                Effects {
                    append_reply: Some(text),
                    ..Default::default()
                }
            }
            (Phase::Connecting | Phase::Ready, PiEvent::Confirm { id, .. }) => {
                run(SessionOp::Confirm(id, false));
                Effects::default()
            }
            (Phase::Running, PiEvent::Confirm { id, message }) => {
                self.phase = Phase::Confirm {
                    current: (id, message),
                    queued: VecDeque::new(),
                };
                Effects {
                    status: Some("次の操作を許可しますか？".into()),
                    refresh: true,
                    show_panel: true,
                    focus_deny: true,
                    ..Default::default()
                }
            }
            (Phase::Confirm { queued, .. }, PiEvent::Confirm { id, message }) => {
                queued.push_back((id, message));
                Effects::default()
            }
            _ => Effects::default(),
        }
    }

    fn note_action(
        &mut self,
        action: std::result::Result<app_notes::Action, &'static str>,
        run: &mut impl FnMut(SessionOp) -> bool,
    ) -> Effects {
        match action {
            Ok(app_notes::Action::Run(prompt)) => {
                let mut effects = self.restart(run, false);
                if matches!(self.phase, Phase::Connecting) {
                    self.notes = NoteScope::Pending(prompt);
                    effects.clear_input = true;
                    effects.clear_reply = true;
                }
                effects
            }
            Ok(app_notes::Action::Local(message)) => Effects {
                status: Some("アプリ別メモ（ローカル）".into()),
                clear_reply: true,
                clear_input: true,
                append_reply: Some(message),
                stop_narrator: true,
                ..Default::default()
            },
            Err(message) => Effects {
                status: Some(message.into()),
                ..Default::default()
            },
        }
    }

    fn on_command(
        &mut self,
        raw: usize,
        input: impl FnOnce() -> String,
        mut run: impl FnMut(SessionOp) -> bool,
    ) -> Effects {
        let id = raw & 0xFFFF;
        let code = (raw >> 16) & 0xFFFF;
        if code != 0 {
            return Effects::default();
        }
        match (&mut self.phase, id) {
            (Phase::Offline, SUBMIT) | (_, STOP) => self.restart(&mut run, false),
            (_, id @ (MODE_GUIDE | MODE_DRY_RUN | MODE_DRIVE)) => {
                let next_mode = match id {
                    MODE_GUIDE => Mode::Guide,
                    MODE_DRY_RUN => Mode::DryRun,
                    MODE_DRIVE => Mode::Drive,
                    _ => unreachable!(),
                };
                if next_mode == self.mode {
                    return Effects::default();
                }
                self.mode = next_mode;
                self.restart(&mut run, true)
            }
            (Phase::Ready, SUBMIT) => {
                let text = input();
                if text.trim().is_empty() {
                    return Effects::default();
                }
                if let Some(args) = text.trim_start().strip_prefix("/notes")
                    && (args.is_empty() || args.starts_with(' '))
                {
                    return self.note_action(app_notes::execute(args), &mut run);
                }
                self.send_prompt(text, true, &mut run)
            }
            (Phase::Confirm { current, queued }, id)
                if id == ALLOW || id == DENY || id == CANCEL =>
            {
                let allow = id == ALLOW;
                let current_id = std::mem::take(&mut current.0);
                let next = queued.pop_front();
                if !run(SessionOp::Confirm(current_id, allow)) {
                    self.phase = Phase::Offline;
                    return Effects {
                        status: Some("接続が切れました".into()),
                        refresh: true,
                        ..Default::default()
                    };
                }
                if let Some(next_current) = next {
                    *current = next_current;
                    Effects {
                        status: Some("次の操作を許可しますか？".into()),
                        refresh: true,
                        focus_deny: true,
                        ..Default::default()
                    }
                } else {
                    self.phase = Phase::Running;
                    Effects {
                        status: Some("応答中…".into()),
                        refresh: true,
                        ..Default::default()
                    }
                }
            }
            (_, CANCEL) => Effects {
                hide_panel: true,
                ..Default::default()
            },
            _ => Effects::default(),
        }
    }
}

pub(super) struct Panel {
    pub session: Session,
    pub dictation: dictation::Dictation,
    pub narrator: narrator::Narrator,
    state: State,
    settings: settings::Settings,
    prefs: VoicePreferences,
    ptt_registered: bool,
    window: HWND,
    transcript: HWND,
    input: HWND,
    reply: HWND,
    status: HWND,
    question: HWND,
    submit: HWND,
    stop: HWND,
    allow: HWND,
    deny: HWND,
}

fn control(
    window: HWND,
    class: PCWSTR,
    label: PCWSTR,
    id: usize,
    style: WINDOW_STYLE,
    [x, y, width, height]: [i32; 4],
) -> Result<HWND> {
    unsafe {
        let hwnd = CreateWindowExW(
            Default::default(),
            class,
            label,
            WS_CHILD | WS_VISIBLE | style,
            x,
            y,
            width,
            height,
            Some(window),
            Some(HMENU(id as _)),
            None,
            None,
        )?;
        SendMessageW(
            hwnd,
            WM_SETFONT,
            Some(WPARAM(GetStockObject(DEFAULT_GUI_FONT).0 as usize)),
            Some(LPARAM(1)),
        );
        Ok(hwnd)
    }
}

impl Panel {
    pub fn create(window: HWND, hotkey: bool) -> Result<Self> {
        let button = |label, id, x, y, width| {
            control(
                window,
                w!("BUTTON"),
                label,
                id,
                WS_TABSTOP,
                [x, y, width, 30],
            )
        };
        let edit = |y, height, flags| {
            control(
                window,
                w!("EDIT"),
                w!(""),
                0,
                WS_TABSTOP
                    | WS_BORDER
                    | WS_VSCROLL
                    | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | flags) as u32),
                [12, y, 556, height],
            )
        };
        let status = control(
            window,
            w!("STATIC"),
            w!("接続中…"),
            0,
            Default::default(),
            [12, 12, 440, 32],
        )?;
        let toggle = button(w!("音声設定"), SETTINGS, 468, 8, 100)?;
        let reply = edit(46, 170, ES_READONLY)?;
        let question = edit(224, 64, ES_READONLY)?;
        let deny = button(w!("拒否"), DENY, 370, 295, 95)?;
        let allow = button(w!("許可"), ALLOW, 473, 295, 95)?;
        let transcript = edit(333, 56, ES_READONLY)?;
        let input = edit(397, 80, ES_WANTRETURN)?;
        let submit = button(w!("送信"), SUBMIT, 473, 489, 95)?;
        let stop = button(w!("停止"), STOP, 370, 489, 95)?;
        button(w!("終了"), EXIT, 12, 489, 75)?;
        let hint = if hotkey {
            w!("緊急停止: Ctrl + Alt + Esc")
        } else {
            w!("緊急停止キーを登録できません")
        };
        control(
            window,
            w!("STATIC"),
            hint,
            0,
            Default::default(),
            [100, 496, 265, 24],
        )?;
        unsafe {
            SendMessageW(reply, EM_SETLIMITTEXT, Some(WPARAM(0)), None);
            let _ = SetFocus(Some(input));
        }
        let state = State::new();
        let settings = settings::Settings::create(window, toggle, reply)?;
        set_text(window, &format!("Pi Freefall [{}]", state.mode.label()));
        let initial_prefs = match VoicePreferences::current() {
            Ok(prefs) => prefs,
            Err(error) => {
                set_text(status, &error);
                VoicePreferences::default()
            }
        };
        let mut panel = Self {
            window,
            transcript,
            input,
            reply,
            status,
            question,
            submit,
            stop,
            allow,
            deny,
            session: Session::start(state.mode),
            dictation: dictation::Dictation::start(),
            narrator: narrator::Narrator::default(),
            state,
            settings,
            prefs: VoicePreferences::default(),
            ptt_registered: false,
        };
        panel.refresh();
        panel.apply_preferences(initial_prefs);
        Ok(panel)
    }

    pub fn mode(&self) -> Mode {
        self.state.mode
    }

    fn refresh(&self) {
        let phase = &self.state.phase;
        let confirming = matches!(phase, Phase::Confirm { .. });
        let offline = matches!(phase, Phase::Offline);
        unsafe {
            let _ = EnableWindow(self.submit, matches!(phase, Phase::Ready) || offline);
            let _ = EnableWindow(self.stop, true);
            let _ = EnableWindow(self.allow, confirming);
            let _ = EnableWindow(self.deny, confirming);
        }
        set_text(self.submit, if offline { "再接続" } else { "送信" });
        match phase {
            Phase::Confirm { current, .. } => set_text(self.question, &current.1),
            _ => set_text(self.question, ""),
        }
    }

    fn apply(&mut self, effects: Effects) {
        if effects.show_panel || effects.clear_reply || effects.window_title.is_some() {
            self.settings.close();
        }
        if let Some(status) = effects.status {
            set_text(self.status, &status);
        }
        if let Some(title) = effects.window_title {
            set_text(self.window, &title);
        }
        if effects.clear_input {
            set_text(self.input, "");
        }
        if effects.clear_reply {
            set_text(self.reply, "");
        }
        if let Some(text) = effects.append_reply {
            append_reply(self.reply, &text);
        }
        if effects.stop_narrator {
            self.narrator.stop();
        }
        if effects.speak_finished && self.prefs.tts_enabled {
            self.narrator.speak(
                &self.prefs.tts_model,
                self.prefs.voice.as_deref(),
                &self.state.reply_buffer,
            );
        }
        if effects.refresh {
            self.refresh();
        }
        if effects.show_panel {
            show_panel(self.window);
        }
        if effects.focus_deny {
            unsafe {
                let _ = SetFocus(Some(self.deny));
            }
        }
        if effects.hide_panel {
            unsafe {
                let _ = ShowWindow(self.window, SW_HIDE);
            }
        }
    }

    fn apply_preferences(&mut self, prefs: VoicePreferences) {
        let should_evict = !prefs.tts_enabled || prefs.tts_model != self.prefs.tts_model;
        self.prefs = prefs;
        if should_evict {
            self.narrator.evict();
        }
        self.dictation
            .configure(self.prefs.asr_enabled.then(|| self.prefs.asr_model.clone()));
        if self.prefs.asr_enabled && !self.ptt_registered {
            match unsafe {
                RegisterHotKey(
                    Some(self.window),
                    PTT,
                    MOD_CONTROL | MOD_NOREPEAT,
                    VK_SPACE.0 as u32,
                )
            } {
                Ok(()) => self.ptt_registered = true,
                Err(_) => set_text(self.status, "音声入力キー (Ctrl + Space) を登録できません"),
            }
        } else if !self.prefs.asr_enabled && self.ptt_registered {
            unsafe {
                let _ = UnregisterHotKey(Some(self.window), PTT);
            }
            self.ptt_registered = false;
        }
    }

    pub fn start_dictation(&mut self) {
        if !self.prefs.asr_enabled || !matches!(self.state.phase, Phase::Ready) {
            return;
        }
        self.narrator.stop();
        if self.dictation.begin(self.prefs.asr_model.clone()) {
            set_text(self.transcript, "録音中… (Ctrl + Space を離すと送信)");
            set_text(self.status, "録音中…");
        }
    }

    pub fn command(&mut self, raw: usize) {
        if self.settings.command(raw) {
            return;
        }
        if raw == STOP {
            self.settings.close();
        }
        let input = self.input;
        let prev_mode = self.state.mode;
        let effects = self.state.on_command(
            raw,
            || read_window_text(input),
            |op| run_op(&mut self.session, op),
        );
        if raw == STOP || self.state.mode != prev_mode {
            self.dictation.cancel();
        }
        self.apply(effects);
    }

    pub fn poll(&mut self) {
        if let Some(prefs) = self.settings.poll() {
            self.apply_preferences(prefs);
        }
        if self.dictation.recording() {
            let held = unsafe {
                (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000 != 0)
                    && (GetAsyncKeyState(VK_SPACE.0 as i32) as u16 & 0x8000 != 0)
            };
            if !held {
                self.dictation.release();
                set_text(self.status, "音声を認識中…");
            }
        }
        if let Some(outcome) = self.dictation.poll() {
            match outcome {
                Ok(raw) => {
                    set_text(self.transcript, &raw);
                    let effects = self
                        .state
                        .submit_voice_prompt(&raw, |op| run_op(&mut self.session, op));
                    self.apply(effects);
                }
                Err(err) => set_text(self.status, &err),
            }
        }
        if let Some(Err(error)) = self.narrator.poll() {
            set_text(self.status, &error);
        }
        for _ in 0..64 {
            if matches!(self.state.phase, Phase::Offline) {
                break;
            }
            let Ok(event) = self.session.events.try_recv() else {
                break;
            };
            let effects = self
                .state
                .on_event(event, |op| run_op(&mut self.session, op));
            self.apply(effects);
        }
    }
}

fn run_op(session: &mut Session, op: SessionOp) -> bool {
    match op {
        SessionOp::Prompt(text) => session.send(Command::Prompt(text)),
        SessionOp::Confirm(id, allow) => session.send(Command::Confirm(id, allow)),
        SessionOp::Stop => {
            session.stop();
            true
        }
        SessionOp::Restart(mode) => session.restart(mode),
    }
}

fn read_window_text(hwnd: HWND) -> String {
    unsafe {
        let mut buf = vec![0; GetWindowTextLengthW(hwnd) as usize + 1];
        let len = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..len as usize])
    }
}

fn set_text(hwnd: HWND, text: &str) {
    unsafe {
        let _ = SetWindowTextW(hwnd, &HSTRING::from(text.replace('\0', "�")));
    }
}

fn append_reply(reply: HWND, text: &str) {
    let text = HSTRING::from(
        text.replace('\0', "�")
            .replace("\r\n", "\n")
            .replace('\n', "\r\n"),
    );
    unsafe {
        let end = GetWindowTextLengthW(reply);
        SendMessageW(
            reply,
            EM_SETSEL,
            Some(WPARAM(end as usize)),
            Some(LPARAM(end as isize)),
        );
        SendMessageW(
            reply,
            EM_REPLACESEL,
            None,
            Some(LPARAM(text.as_ptr() as isize)),
        );
        SendMessageW(reply, EM_SCROLLCARET, None, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dispatch(ops: &mut Vec<SessionOp>, succeed: bool) -> impl FnMut(SessionOp) -> bool + '_ {
        move |op| {
            ops.push(op);
            succeed
        }
    }

    fn running_state() -> State {
        let mut state = State::new();
        let mut ops = Vec::new();
        let _ = state.on_event(PiEvent::Ready, dispatch(&mut ops, true));
        let _ = state.on_command(SUBMIT, || "hello".into(), dispatch(&mut ops, true));
        assert_eq!(state.phase, Phase::Running);
        state
    }

    #[test]
    fn confirm_events_queue_fifo_and_drain_without_dropping_ids() {
        let mut state = running_state();
        let mut ops = Vec::new();

        let first = state.on_event(
            PiEvent::Confirm {
                id: "c1".into(),
                message: "first".into(),
            },
            dispatch(&mut ops, true),
        );
        assert_eq!(
            first,
            Effects {
                status: Some("次の操作を許可しますか？".into()),
                refresh: true,
                show_panel: true,
                focus_deny: true,
                ..Default::default()
            }
        );

        let second = state.on_event(
            PiEvent::Confirm {
                id: "c2".into(),
                message: "second".into(),
            },
            dispatch(&mut ops, true),
        );
        let third = state.on_event(
            PiEvent::Confirm {
                id: "c3".into(),
                message: "third".into(),
            },
            dispatch(&mut ops, true),
        );
        assert_eq!(second, Effects::default());
        assert_eq!(third, Effects::default());
        assert_eq!(
            state.phase,
            Phase::Confirm {
                current: ("c1".into(), "first".into()),
                queued: VecDeque::from([
                    ("c2".into(), "second".into()),
                    ("c3".into(), "third".into()),
                ]),
            }
        );

        let allow_first = state.on_command(ALLOW, String::new, dispatch(&mut ops, true));
        assert_eq!(
            allow_first,
            Effects {
                status: Some("次の操作を許可しますか？".into()),
                refresh: true,
                focus_deny: true,
                ..Default::default()
            }
        );
        assert_eq!(
            state.phase,
            Phase::Confirm {
                current: ("c2".into(), "second".into()),
                queued: VecDeque::from([("c3".into(), "third".into())]),
            }
        );

        let cancel_second = state.on_command(CANCEL, String::new, dispatch(&mut ops, true));
        assert_eq!(
            cancel_second,
            Effects {
                status: Some("次の操作を許可しますか？".into()),
                refresh: true,
                focus_deny: true,
                ..Default::default()
            }
        );
        assert_eq!(
            state.phase,
            Phase::Confirm {
                current: ("c3".into(), "third".into()),
                queued: VecDeque::new(),
            }
        );

        let deny_third = state.on_command(DENY, String::new, dispatch(&mut ops, true));
        assert_eq!(
            deny_third,
            Effects {
                status: Some("応答中…".into()),
                refresh: true,
                ..Default::default()
            }
        );
        assert_eq!(state.phase, Phase::Running);
        assert_eq!(
            ops,
            vec![
                SessionOp::Confirm("c1".into(), true),
                SessionOp::Confirm("c2".into(), false),
                SessionOp::Confirm("c3".into(), false),
            ]
        );
    }

    #[test]
    fn preready_and_ready_confirms_are_denied_immediately() {
        let mut state = State::new();
        let mut ops = Vec::new();
        let effects = state.on_event(
            PiEvent::Confirm {
                id: "early".into(),
                message: "nope".into(),
            },
            dispatch(&mut ops, true),
        );
        assert_eq!(effects, Effects::default());
        assert_eq!(state.phase, Phase::Connecting);

        let _ = state.on_event(PiEvent::Ready, dispatch(&mut ops, true));
        let effects = state.on_event(
            PiEvent::Confirm {
                id: "idle".into(),
                message: "nope".into(),
            },
            dispatch(&mut ops, true),
        );
        assert_eq!(effects, Effects::default());
        assert_eq!(state.phase, Phase::Ready);
        assert_eq!(
            ops,
            vec![
                SessionOp::Confirm("early".into(), false),
                SessionOp::Confirm("idle".into(), false),
            ]
        );
    }

    #[test]
    fn error_stops_background_session_and_enters_offline() {
        let mut state = running_state();
        let mut ops = Vec::new();

        let effects = state.on_event(PiEvent::Error("Pi failed".into()), dispatch(&mut ops, true));
        assert_eq!(state.phase, Phase::Offline);
        assert_eq!(ops, vec![SessionOp::Stop]);
        assert_eq!(
            effects,
            Effects {
                status: Some("Pi failed".into()),
                stop_narrator: true,
                refresh: true,
                ..Default::default()
            }
        );

        let ignored = state.on_event(PiEvent::Ready, dispatch(&mut ops, true));
        assert_eq!(ignored, Effects::default());
        assert_eq!(state.phase, Phase::Offline);
        assert_eq!(ops, vec![SessionOp::Stop]);
    }

    #[test]
    fn stop_works_from_every_phase_and_discards_queued_confirmations() {
        let phases = [
            Phase::Connecting,
            Phase::Ready,
            Phase::Running,
            Phase::Confirm {
                current: ("c1".into(), "first".into()),
                queued: VecDeque::from([("c2".into(), "second".into())]),
            },
            Phase::Offline,
        ];

        for initial in phases {
            let mut state = State {
                phase: initial,
                ..State::new()
            };
            let mut ops = Vec::new();
            let effects = state.on_command(STOP, String::new, dispatch(&mut ops, true));
            assert_eq!(state.phase, Phase::Connecting);
            assert_eq!(ops, vec![SessionOp::Restart(Mode::Guide)]);
            assert_eq!(
                effects,
                Effects {
                    status: Some("再接続中…".into()),
                    stop_narrator: true,
                    refresh: true,
                    ..Default::default()
                }
            );
        }
    }

    #[test]
    fn switching_mode_restarts_session_updates_title_and_discards_confirmations() {
        let mut state = State {
            phase: Phase::Confirm {
                current: ("c1".into(), "first".into()),
                queued: VecDeque::from([("c2".into(), "second".into())]),
            },
            ..State::new()
        };
        let mut ops = Vec::new();

        let same = state.on_command(MODE_GUIDE, String::new, dispatch(&mut ops, true));
        assert_eq!(same, Effects::default());
        assert!(ops.is_empty());

        let effects = state.on_command(MODE_DRIVE, String::new, dispatch(&mut ops, true));
        assert_eq!(state.mode, Mode::Drive);
        assert_eq!(state.phase, Phase::Connecting);
        assert_eq!(ops, vec![SessionOp::Restart(Mode::Drive)]);
        assert_eq!(
            effects,
            Effects {
                status: Some("再接続中…".into()),
                window_title: Some("Pi Freefall [Drive]".into()),
                stop_narrator: true,
                refresh: true,
                ..Default::default()
            }
        );

        let dry_run = state.on_command(MODE_DRY_RUN, String::new, dispatch(&mut ops, true));
        assert_eq!(state.mode, Mode::DryRun);
        assert_eq!(state.phase, Phase::Connecting);
        assert_eq!(
            ops,
            vec![
                SessionOp::Restart(Mode::Drive),
                SessionOp::Restart(Mode::DryRun),
            ]
        );
        assert_eq!(
            dry_run,
            Effects {
                status: Some("再接続中…".into()),
                window_title: Some("Pi Freefall [Dry-run]".into()),
                stop_narrator: true,
                refresh: true,
                ..Default::default()
            }
        );
    }

    #[test]
    fn notes_run_in_a_fresh_session_then_discard_context() {
        let mut state = State::new();
        let mut ops = vec![];
        state.on_event(PiEvent::Ready, dispatch(&mut ops, true));
        state.note_action(
            Ok(app_notes::Action::Run("private".into())),
            &mut dispatch(&mut ops, true),
        );
        assert_eq!(ops, [SessionOp::Restart(Mode::Guide)]);
        state.on_event(PiEvent::Ready, dispatch(&mut ops, true));
        let result = state.on_event(PiEvent::Finished, dispatch(&mut ops, true));
        assert!(!result.speak_finished);
        state.submit_voice_prompt("blocked", dispatch(&mut ops, true));
        state.on_event(PiEvent::Ready, dispatch(&mut ops, true));
        state.submit_voice_prompt("通常", dispatch(&mut ops, true));
        assert_eq!(
            ops,
            [
                SessionOp::Restart(Mode::Guide),
                SessionOp::Prompt("private".into()),
                SessionOp::Restart(Mode::Guide),
                SessionOp::Prompt("通常".into()),
            ]
        );
    }

    #[test]
    fn stop_cancels_pending_note_prompt() {
        let mut state = State::new();
        let mut ops = vec![];
        state.on_event(PiEvent::Ready, dispatch(&mut ops, true));
        state.note_action(
            Ok(app_notes::Action::Run("private".into())),
            &mut dispatch(&mut ops, true),
        );
        state.on_command(STOP, String::new, dispatch(&mut ops, true));
        state.on_event(PiEvent::Ready, dispatch(&mut ops, true));
        assert_eq!(
            ops,
            [
                SessionOp::Restart(Mode::Guide),
                SessionOp::Restart(Mode::Guide)
            ]
        );
    }

    #[test]
    fn invalid_routine_commands_never_reach_pi() {
        let mut state = State::new();
        state.phase = Phase::Ready;
        let mut ops = Vec::new();
        for text in ["/routine save 朝", "/routine unknown"] {
            let effects = state.on_command(SUBMIT, || text.into(), dispatch(&mut ops, true));
            assert!(effects.status.is_some());
            assert!(!effects.clear_input);
        }
        state.submit_voice_prompt("/routine save 朝 予定", dispatch(&mut ops, true));
        assert_eq!(state.phase, Phase::Ready);
        assert!(ops.is_empty());
    }

    #[test]
    fn browser_guidance_stays_local_for_text_and_voice() {
        let mut state = State {
            mode: Mode::Guide,
            phase: Phase::Ready,
            ..State::new()
        };
        let typed = state.on_command(SUBMIT, || "Next Tab".into(), |_| panic!());
        assert!(typed.clear_input && typed.clear_reply && typed.speak_finished);
        assert_eq!(
            typed.append_reply.as_deref(),
            Some(state.reply_buffer.as_str())
        );
        assert!(state.reply_buffer.contains("Ctrl+Tab"));
        state.mode = Mode::DryRun;
        let spoken = state.submit_voice_prompt("ページ内検索", |_| panic!());
        assert!(!spoken.clear_input);
        assert!(
            spoken
                .append_reply
                .unwrap()
                .contains("Ctrl+F を押す操作です（未実行）")
        );
        assert_eq!(state.phase, Phase::Ready);
    }

    #[test]
    fn empty_and_slash_prompts_are_rejected_without_leaving_ready() {
        let mut state = State::new();
        let mut ops = Vec::new();
        let _ = state.on_event(PiEvent::Ready, dispatch(&mut ops, true));

        for blank in ["", "   \r\n\t "] {
            let effects = state.on_command(SUBMIT, || blank.into(), dispatch(&mut ops, true));
            assert_eq!(effects, Effects::default());
            assert_eq!(state.phase, Phase::Ready);
        }

        for slash in ["/help", "  /compact"] {
            let effects = state.on_command(SUBMIT, || slash.into(), dispatch(&mut ops, true));
            assert_eq!(
                effects,
                Effects {
                    status: Some("スラッシュコマンドは無効です".into()),
                    ..Default::default()
                }
            );
            assert_eq!(state.phase, Phase::Ready);
        }
        assert!(ops.is_empty());

        let failed = state.on_command(SUBMIT, || "hello".into(), dispatch(&mut ops, false));
        assert_eq!(state.phase, Phase::Offline);
        assert_eq!(
            failed,
            Effects {
                status: Some("接続が切れました".into()),
                stop_narrator: true,
                refresh: true,
                ..Default::default()
            }
        );

        let _ = state.on_command(STOP, String::new, dispatch(&mut ops, true));
        let _ = state.on_event(PiEvent::Ready, dispatch(&mut ops, true));
        let sent = state.on_command(SUBMIT, || "hello".into(), dispatch(&mut ops, true));
        assert_eq!(state.phase, Phase::Running);
        assert_eq!(
            sent,
            Effects {
                status: Some("送信中…".into()),
                clear_input: true,
                clear_reply: true,
                stop_narrator: true,
                refresh: true,
                ..Default::default()
            }
        );
        assert_eq!(
            ops,
            vec![
                SessionOp::Prompt("hello".into()),
                SessionOp::Restart(Mode::Guide),
                SessionOp::Prompt("hello".into()),
            ]
        );
    }

    #[test]
    fn nonzero_command_codes_ignored_and_escape_hides_outside_confirm() {
        let mut state = State::new();
        let mut ops = Vec::new();
        let _ = state.on_event(PiEvent::Ready, dispatch(&mut ops, true));

        let ignored = state.on_command(
            (0x0300 << 16) | SUBMIT,
            || "hello".into(),
            dispatch(&mut ops, true),
        );
        assert_eq!(ignored, Effects::default());
        assert_eq!(state.phase, Phase::Ready);
        assert!(ops.is_empty());

        let escaped = state.on_command(CANCEL, String::new, dispatch(&mut ops, true));
        assert_eq!(
            escaped,
            Effects {
                hide_panel: true,
                ..Default::default()
            }
        );
        assert_eq!(state.phase, Phase::Ready);
        assert!(ops.is_empty());
    }

    #[test]
    fn voice_prompt_submits_japanese_without_clearing_input_and_ignores_invalid_or_non_ready() {
        let mut state = State::new();
        let mut ops = Vec::new();

        assert_eq!(
            state.submit_voice_prompt("こんにちは", dispatch(&mut ops, true)),
            Effects::default()
        );
        assert_eq!(state.phase, Phase::Connecting);
        assert!(ops.is_empty());

        let _ = state.on_event(PiEvent::Ready, dispatch(&mut ops, true));

        for invalid in ["", "　\n", " /quit", "\n/new", "a\0b"] {
            let effects = state.submit_voice_prompt(invalid, dispatch(&mut ops, true));
            assert_eq!(
                effects,
                Effects {
                    status: Some("空またはコマンドの音声入力を無視しました".into()),
                    ..Default::default()
                }
            );
            assert_eq!(state.phase, Phase::Ready);
        }
        assert!(ops.is_empty());

        let sent = state.submit_voice_prompt("　こんにちは。\n", dispatch(&mut ops, true));
        assert_eq!(state.phase, Phase::Running);
        assert_eq!(
            sent,
            Effects {
                status: Some("送信中…".into()),
                clear_input: false,
                clear_reply: true,
                stop_narrator: true,
                refresh: true,
                ..Default::default()
            }
        );
        assert_eq!(ops, vec![SessionOp::Prompt("こんにちは。".into())]);

        assert_eq!(
            state.submit_voice_prompt("無視される入力", dispatch(&mut ops, true)),
            Effects::default()
        );
        assert_eq!(state.phase, Phase::Running);
        assert_eq!(ops.len(), 1);
    }

    #[test]
    fn empty_reply_after_a_normal_turn_neither_replays_work_nor_speaks() {
        let mut state = running_state();
        let mut ops = Vec::new();
        state.on_event(PiEvent::Text("回答".into()), dispatch(&mut ops, true));
        state.on_event(PiEvent::Finished, dispatch(&mut ops, true));

        for delta in [None, Some("　\n")] {
            state.on_command(SUBMIT, || "次".into(), dispatch(&mut ops, true));
            state.on_event(
                PiEvent::Tool("computer_click".into()),
                dispatch(&mut ops, true),
            );
            if let Some(text) = delta {
                state.on_event(PiEvent::Text(text.into()), dispatch(&mut ops, true));
            }
            let effects = state.on_event(PiEvent::Finished, dispatch(&mut ops, true));
            assert!(effects.status.unwrap().contains("応答が空"));
            assert!(!effects.speak_finished);
            assert_eq!(state.phase, Phase::Ready);
            assert_eq!(ops, [SessionOp::Prompt("次".into())]);
            ops.clear();
        }
    }

    #[test]
    fn finished_from_running_triggers_narration_and_interruption_stops_narrator() {
        let mut state = State::new();
        let mut ops = Vec::new();

        let ready = state.on_event(PiEvent::Ready, dispatch(&mut ops, true));
        assert_eq!(
            ready,
            Effects {
                status: Some("送信できます".into()),
                speak_finished: false,
                refresh: true,
                ..Default::default()
            }
        );
        assert_eq!(state.phase, Phase::Ready);

        let prompt = state.on_command(SUBMIT, || "hello".into(), dispatch(&mut ops, true));
        assert!(prompt.stop_narrator);
        assert!(!prompt.speak_finished);
        assert_eq!(state.phase, Phase::Running);

        state.on_event(PiEvent::Text("回答".into()), dispatch(&mut ops, true));
        let finished = state.on_event(PiEvent::Finished, dispatch(&mut ops, true));
        assert_eq!(
            finished,
            Effects {
                status: Some("送信できます".into()),
                speak_finished: true,
                refresh: true,
                ..Default::default()
            }
        );
        assert_eq!(state.phase, Phase::Ready);

        let voice = state.submit_voice_prompt("こんにちは", dispatch(&mut ops, true));
        assert!(voice.stop_narrator);
        assert!(!voice.speak_finished);

        let mode_switch = state.on_command(MODE_DRIVE, String::new, dispatch(&mut ops, true));
        assert!(mode_switch.stop_narrator);
        assert!(!mode_switch.speak_finished);

        let stop = state.on_command(STOP, String::new, dispatch(&mut ops, true));
        assert!(stop.stop_narrator);
        assert!(!stop.speak_finished);

        let disconnected = state.on_event(PiEvent::Disconnected, dispatch(&mut ops, true));
        assert!(disconnected.stop_narrator);
        assert!(!disconnected.speak_finished);
        assert_eq!(state.phase, Phase::Offline);

        let mut err_state = running_state();
        let error = err_state.on_event(PiEvent::Error("boom".into()), dispatch(&mut ops, true));
        assert!(error.stop_narrator);
        assert!(!error.speak_finished);
    }
}
