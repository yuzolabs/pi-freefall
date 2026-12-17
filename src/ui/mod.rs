mod dictation;
mod narrator;
mod panel;
mod session;

use panel::Panel;
use pi_freefall::pi::Mode;
use std::{cell::RefCell, mem::size_of};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
    core::{Error, Result, w},
};

const TRAY: u32 = WM_APP + 1;
const OPEN: usize = 101;
const EXIT: usize = 102;
const MODE_GUIDE: usize = 103;
const MODE_DRY_RUN: usize = 104;
const MODE_DRIVE: usize = 105;
const STOP: usize = 3;
const SUBMIT: usize = 4;
const ALLOW: usize = 5;
const DENY: usize = 6;
const HOTKEY: i32 = 1;
const PTT: i32 = 2;

struct TrayState {
    icon: NOTIFYICONDATAW,
    taskbar_created: u32,
}

thread_local! {
    static PANEL: RefCell<Option<Panel>> = const {RefCell::new(None)};
    static TRAY_STATE: RefCell<Option<TrayState>> = const {RefCell::new(None)};
}

pub fn run_tray() -> Result<()> {
    unsafe {
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        let class = WNDCLASSW {
            hInstance: instance,
            lpszClassName: w!("PiFreefallWindow"),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: LoadIconW(None, IDI_APPLICATION)?,
            hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
            lpfnWndProc: Some(window_proc),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(Error::from_thread());
        }
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let ex_style = WINDOW_EX_STYLE::default();
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 580,
            bottom: 560,
        };
        AdjustWindowRectEx(&mut rect, style, false, ex_style)?;
        let hwnd = CreateWindowExW(
            ex_style,
            class.lpszClassName,
            w!("Pi Freefall [Guide]"),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            rect.right - rect.left,
            rect.bottom - rect.top,
            None,
            None,
            Some(instance),
            None,
        )?;
        let hotkey = RegisterHotKey(
            Some(hwnd),
            HOTKEY,
            MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
            VK_ESCAPE.0 as u32,
        )
        .is_ok();
        let panel = match Panel::create(hwnd, hotkey) {
            Ok(panel) => panel,
            Err(error) => {
                if hotkey {
                    let _ = UnregisterHotKey(Some(hwnd), HOTKEY);
                }
                let _ = DestroyWindow(hwnd);
                return Err(error);
            }
        };
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        let mut icon = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: TRAY,
            hIcon: class.hIcon,
            ..Default::default()
        };
        for (slot, ch) in icon.szTip.iter_mut().zip("Pi Freefall".encode_utf16()) {
            *slot = ch;
        }
        let cleanup_startup = |panel: Panel| {
            if hotkey {
                let _ = UnregisterHotKey(Some(hwnd), HOTKEY);
            }
            let _ = UnregisterHotKey(Some(hwnd), PTT);
            let _ = DestroyWindow(hwnd);
            panel.narrator.shutdown();
            panel.dictation.shutdown();
            panel.session.shutdown();
        };
        if SetTimer(Some(hwnd), 1, 32, None) == 0 {
            let error = Error::from_thread();
            cleanup_startup(panel);
            return Err(error);
        }
        if let Err(error) = Shell_NotifyIconW(NIM_ADD, &icon).ok() {
            let _ = KillTimer(Some(hwnd), 1);
            cleanup_startup(panel);
            return Err(error);
        }
        TRAY_STATE.with(|s| {
            s.replace(Some(TrayState {
                icon,
                taskbar_created,
            }))
        });
        PANEL.with(|p| p.replace(Some(panel)));
        show_panel(hwnd);
        let mut msg = MSG::default();
        let result = loop {
            match GetMessageW(&mut msg, None, 0, 0).0 {
                -1 => break Err(Error::from_thread()),
                0 => break Ok(()),
                _ => {}
            }
            if !IsDialogMessageW(hwnd, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        };
        let _ = TRAY_STATE.take();
        let _ = Shell_NotifyIconW(NIM_DELETE, &icon);
        if hotkey {
            let _ = UnregisterHotKey(Some(hwnd), HOTKEY);
        }
        let _ = UnregisterHotKey(Some(hwnd), PTT);
        let _ = DestroyWindow(hwnd);
        if let Some(panel) = PANEL.take() {
            panel.narrator.shutdown();
            panel.dictation.shutdown();
            panel.session.shutdown();
        }
        result
    }
}

fn show_panel(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_RESTORE);
        let _ = SetForegroundWindow(hwnd);
    }
}

fn tray_menu(hwnd: HWND) -> Result<()> {
    let current = PANEL.with(|slot| {
        slot.try_borrow()
            .ok()
            .and_then(|panel| panel.as_ref().map(Panel::mode))
            .unwrap_or_default()
    });
    unsafe {
        let mut pos = POINT::default();
        GetCursorPos(&mut pos)?;
        let menu = CreatePopupMenu()?;
        let result = (|| {
            AppendMenuW(menu, MF_STRING, OPEN, w!("開く"))?;
            AppendMenuW(menu, MF_STRING, STOP, w!("緊急停止"))?;
            AppendMenuW(menu, MF_SEPARATOR, 0, None)?;
            for (id, mode, label) in [
                (MODE_GUIDE, Mode::Guide, w!("モード: Guide")),
                (MODE_DRY_RUN, Mode::DryRun, w!("モード: Dry-run")),
                (MODE_DRIVE, Mode::Drive, w!("モード: Drive")),
            ] {
                let flags = MF_STRING
                    | if current == mode {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    };
                AppendMenuW(menu, flags, id, label)?;
            }
            AppendMenuW(menu, MF_SEPARATOR, 0, None)?;
            AppendMenuW(menu, MF_STRING, EXIT, w!("終了"))?;
            let _ = SetForegroundWindow(hwnd);
            let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON, pos.x, pos.y, Some(0), hwnd, None);
            PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0))
        })();
        let _ = DestroyMenu(menu);
        result
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CLOSE => {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            TRAY => match l.0 as u32 {
                WM_LBUTTONUP => show_panel(hwnd),
                WM_RBUTTONUP => tray_menu(hwnd).unwrap_or_else(|_| show_panel(hwnd)),
                _ => {}
            },
            WM_COMMAND if (w.0 & 0xFFFF) == OPEN && ((w.0 >> 16) & 0xFFFF) == 0 => {
                show_panel(hwnd);
            }
            WM_COMMAND if (w.0 & 0xFFFF) == EXIT && ((w.0 >> 16) & 0xFFFF) == 0 => {
                PostQuitMessage(0);
            }
            WM_COMMAND | WM_HOTKEY | WM_TIMER => {
                PANEL.with(|slot| {
                    // Win32 may synchronously notify the parent during edit updates.
                    if let Ok(mut panel) = slot.try_borrow_mut()
                        && let Some(panel) = panel.as_mut()
                    {
                        match msg {
                            WM_TIMER => panel.poll(),
                            WM_HOTKEY if w.0 == HOTKEY as usize => panel.command(STOP),
                            WM_HOTKEY if w.0 == PTT as usize => panel.start_dictation(),
                            WM_COMMAND => panel.command(w.0),
                            _ => {}
                        }
                    }
                });
            }
            _ => {
                let handled = TRAY_STATE.with(|slot| {
                    if let Ok(slot) = slot.try_borrow()
                        && let Some(state) = slot.as_ref()
                        && state.taskbar_created != 0
                        && msg == state.taskbar_created
                    {
                        let _ = Shell_NotifyIconW(NIM_ADD, &state.icon);
                        true
                    } else {
                        false
                    }
                });
                if !handled {
                    return DefWindowProcW(hwnd, msg, w, l);
                }
            }
        }
        LRESULT(0)
    }
}
