use super::{
    session::{Command, Session},
    *,
};
use pi_freefall::pi::PiEvent;
use windows::{
    Win32::UI::Controls::*,
    core::{HSTRING, PCWSTR},
};

enum Phase {
    Connecting,
    Ready,
    Running,
    Confirm(String),
    Offline,
}

pub(super) struct Panel {
    pub session: Session,
    phase: Phase,
    window: HWND,
    input: HWND,
    reply: HWND,
    status: HWND,
    question: HWND,
    submit: HWND,
    stop: HWND,
    allow: HWND,
    deny: HWND,
}

impl Panel {
    pub fn create(window: HWND, hotkey: bool) -> Result<Self> {
        let control = |class: PCWSTR,
                       label: PCWSTR,
                       id: usize,
                       style: WINDOW_STYLE,
                       x,
                       y,
                       width,
                       height| unsafe {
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
            Ok::<_, Error>(hwnd)
        };
        let button =
            |label, id, x, y, width| control(w!("BUTTON"), label, id, WS_TABSTOP, x, y, width, 30);
        let edit = |y, height, flags| {
            control(
                w!("EDIT"),
                w!(""),
                0,
                WS_TABSTOP
                    | WS_BORDER
                    | WS_VSCROLL
                    | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | flags) as u32),
                12,
                y,
                556,
                height,
            )
        };
        let status = control(
            w!("STATIC"),
            w!("接続中…"),
            0,
            Default::default(),
            12,
            12,
            556,
            32,
        )?;
        let reply = edit(46, 170, ES_READONLY)?;
        let question = edit(224, 64, ES_READONLY)?;
        let deny = button(w!("拒否"), DENY, 370, 295, 95)?;
        let allow = button(w!("許可"), ALLOW, 473, 295, 95)?;
        let input = edit(333, 80, ES_WANTRETURN)?;
        let submit = button(w!("送信"), SUBMIT, 473, 425, 95)?;
        let stop = button(w!("停止"), STOP, 370, 425, 95)?;
        button(w!("終了"), EXIT, 12, 425, 75)?;
        let hint = if hotkey {
            w!("緊急停止: Ctrl + Alt + Esc")
        } else {
            w!("緊急停止キーを登録できません")
        };
        control(w!("STATIC"), hint, 0, Default::default(), 100, 432, 265, 24)?;
        unsafe {
            SendMessageW(reply, EM_SETLIMITTEXT, Some(WPARAM(0)), None);
            let _ = SetFocus(Some(input));
        }
        let panel = Self {
            window,
            input,
            reply,
            status,
            question,
            submit,
            stop,
            allow,
            deny,
            session: Session::start(),
            phase: Phase::Connecting,
        };
        panel.refresh();
        Ok(panel)
    }

    fn refresh(&self) {
        let confirming = matches!(self.phase, Phase::Confirm(_));
        let offline = matches!(self.phase, Phase::Offline);
        unsafe {
            let _ = EnableWindow(self.submit, matches!(self.phase, Phase::Ready) || offline);
            let _ = EnableWindow(
                self.stop,
                matches!(self.phase, Phase::Running | Phase::Confirm(_)),
            );
            let _ = EnableWindow(self.allow, confirming);
            let _ = EnableWindow(self.deny, confirming);
        }
        set_text(self.submit, if offline { "再接続" } else { "送信" });
        if !confirming {
            set_text(self.question, "");
        }
    }

    pub fn command(&mut self, id: usize) {
        let sent = match (&self.phase, id) {
            (Phase::Offline, SUBMIT) | (Phase::Running | Phase::Confirm(_), STOP) => {
                self.phase = Phase::Connecting;
                set_text(self.status, "再接続中…");
                self.session.restart()
            }
            (Phase::Ready, SUBMIT) => {
                let text = unsafe {
                    let mut buf = vec![0; GetWindowTextLengthW(self.input) as usize + 1];
                    let len = GetWindowTextW(self.input, &mut buf);
                    String::from_utf16_lossy(&buf[..len as usize])
                };
                if text.trim().is_empty() {
                    return;
                }
                self.phase = Phase::Running;
                set_text(self.reply, "");
                set_text(self.status, "送信中…");
                self.session.send(Command::Prompt(text))
            }
            (Phase::Confirm(key), ALLOW | DENY) => {
                let sent = self
                    .session
                    .send(Command::Confirm(key.clone(), id == ALLOW));
                self.phase = Phase::Running;
                set_text(self.status, "応答中…");
                sent
            }
            _ => return,
        };
        if !sent {
            self.phase = Phase::Offline;
            set_text(self.status, "接続が切れました");
        }
        self.refresh();
    }

    pub fn poll(&mut self) {
        for _ in 0..64 {
            let Ok(event) = self.session.events.try_recv() else {
                break;
            };
            match (&self.phase, event) {
                (Phase::Offline, _) => break,
                (_, PiEvent::Disconnected) => {
                    self.phase = Phase::Offline;
                    set_text(self.status, "接続が切れました");
                }
                (_, PiEvent::Error(error)) => {
                    self.phase = Phase::Offline;
                    set_text(self.status, &error);
                }
                (Phase::Connecting, PiEvent::Ready) | (Phase::Running, PiEvent::Finished) => {
                    self.phase = Phase::Ready;
                    set_text(self.status, "送信できます");
                }
                (Phase::Running, PiEvent::Started) => {
                    set_text(self.status, "応答中…");
                    continue;
                }
                (Phase::Running, PiEvent::Tool(tool)) => {
                    set_text(self.status, &tool);
                    continue;
                }
                (Phase::Running, PiEvent::Text(text)) => {
                    append_reply(self.reply, &text);
                    continue;
                }
                (Phase::Running, PiEvent::Confirm { id, message }) => {
                    self.phase = Phase::Confirm(id);
                    set_text(self.status, "次の操作を許可しますか？");
                    set_text(self.question, &message);
                    self.refresh();
                    show_panel(self.window);
                    unsafe {
                        let _ = SetFocus(Some(self.deny));
                    }
                    continue;
                }
                _ => continue,
            }
            self.refresh();
        }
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
