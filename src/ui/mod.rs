mod panel;
mod session;

use panel::Panel;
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
const STOP: usize = 3;
const SUBMIT: usize = 4;
const ALLOW: usize = 5;
const DENY: usize = 6;
const HOTKEY: i32 = 1;

thread_local! {
    static PANEL: RefCell<Option<Panel>> = const {RefCell::new(None)};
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
        let hwnd = CreateWindowExW(
            Default::default(),
            class.lpszClassName,
            w!("Pi Freefall"),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            600,
            515,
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
        let panel = Panel::create(hwnd, hotkey)?;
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
        if SetTimer(Some(hwnd), 1, 32, None) == 0 {
            return Err(Error::from_thread());
        }
        Shell_NotifyIconW(NIM_ADD, &icon).ok()?;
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
        let _ = Shell_NotifyIconW(NIM_DELETE, &icon);
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY);
        let _ = DestroyWindow(hwnd);
        if let Some(panel) = PANEL.take() {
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
    unsafe {
        let mut pos = POINT::default();
        GetCursorPos(&mut pos)?;
        let menu = CreatePopupMenu()?;
        let result = (|| {
            AppendMenuW(menu, MF_STRING, OPEN, w!("開く"))?;
            AppendMenuW(menu, MF_STRING, STOP, w!("緊急停止"))?;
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
            WM_COMMAND if w.0 == OPEN => show_panel(hwnd),
            WM_COMMAND if w.0 == EXIT => PostQuitMessage(0),
            WM_COMMAND | WM_HOTKEY | WM_TIMER => {
                PANEL.with(|slot| {
                    // Win32 may synchronously notify the parent during edit updates.
                    if let Ok(mut panel) = slot.try_borrow_mut()
                        && let Some(panel) = panel.as_mut()
                    {
                        match msg {
                            WM_TIMER => panel.poll(),
                            WM_HOTKEY if w.0 == HOTKEY as usize => panel.command(STOP),
                            WM_COMMAND => panel.command(w.0),
                            _ => {}
                        }
                    }
                });
            }
            _ => return DefWindowProcW(hwnd, msg, w, l),
        }
        LRESULT(0)
    }
}
