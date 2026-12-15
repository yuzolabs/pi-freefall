#![windows_subsystem = "windows"]

mod ui;

fn main() {
    if let Err(error) = ui::run_tray() {
        use windows::{
            Win32::UI::WindowsAndMessaging::*,
            core::{HSTRING, w},
        };
        unsafe {
            MessageBoxW(
                None,
                &HSTRING::from(format!("起動できませんでした。\n{error}")),
                w!("Pi Freefall"),
                MB_ICONERROR,
            );
        }
        std::process::exit(1);
    }
}
