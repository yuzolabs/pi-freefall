"""End-to-end Windows smoke tests for the compiled pi-freefall.exe binary."""

from __future__ import annotations

import ctypes
from ctypes import wintypes
import os
from pathlib import Path
import subprocess
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
EXE = ROOT / "target" / "debug" / "pi-freefall.exe"
GUARD_EXTENSION = ROOT / "bridge" / "freefall-guard.ts"

WINDOW_CLASS = "PiFreefallWindow"

OPEN = 101
EXIT = 102
MODE_DRY_RUN = 104
MODE_DRIVE = 105
STOP = 3
SUBMIT = 4
SETTINGS = 110

WM_CLOSE = 0x0010
WM_COMMAND = 0x0111
WM_GETTEXT = 0x000D
WM_GETTEXTLENGTH = 0x000E
SMTO_ABORTIFHUNG = 0x0002

TH32CS_SNAPPROCESS = 0x00000002
MAX_PATH = 260
INVALID_HANDLE_VALUE = ctypes.c_void_p(-1).value


class PROCESSENTRY32W(ctypes.Structure):
    _fields_ = [
        ("dwSize", wintypes.DWORD),
        ("cntUsage", wintypes.DWORD),
        ("th32ProcessID", wintypes.DWORD),
        ("th32DefaultHeapID", ctypes.c_size_t),
        ("th32ModuleID", wintypes.DWORD),
        ("cntThreads", wintypes.DWORD),
        ("th32ParentProcessID", wintypes.DWORD),
        ("pcPriClassBase", wintypes.LONG),
        ("dwFlags", wintypes.DWORD),
        ("szExeFile", ctypes.c_wchar * MAX_PATH),
    ]


WNDENUMPROC = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)

kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
kernel32.CreateToolhelp32Snapshot.argtypes = [wintypes.DWORD, wintypes.DWORD]
kernel32.CreateToolhelp32Snapshot.restype = wintypes.HANDLE
kernel32.Process32FirstW.argtypes = [
    wintypes.HANDLE,
    ctypes.POINTER(PROCESSENTRY32W),
]
kernel32.Process32FirstW.restype = wintypes.BOOL
kernel32.Process32NextW.argtypes = [
    wintypes.HANDLE,
    ctypes.POINTER(PROCESSENTRY32W),
]
kernel32.Process32NextW.restype = wintypes.BOOL
kernel32.CloseHandle.argtypes = [wintypes.HANDLE]
kernel32.CloseHandle.restype = wintypes.BOOL

user32 = ctypes.WinDLL("user32", use_last_error=True)
user32.EnumWindows.argtypes = [WNDENUMPROC, wintypes.LPARAM]
user32.EnumWindows.restype = wintypes.BOOL
user32.EnumChildWindows.argtypes = [wintypes.HWND, WNDENUMPROC, wintypes.LPARAM]
user32.EnumChildWindows.restype = wintypes.BOOL
user32.GetWindowThreadProcessId.argtypes = [
    wintypes.HWND,
    ctypes.POINTER(wintypes.DWORD),
]
user32.GetWindowThreadProcessId.restype = wintypes.DWORD
user32.GetClassNameW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
user32.GetClassNameW.restype = ctypes.c_int
user32.GetDlgItem.argtypes = [wintypes.HWND, ctypes.c_int]
user32.GetDlgItem.restype = wintypes.HWND
user32.GetDlgCtrlID.argtypes = [wintypes.HWND]
user32.GetDlgCtrlID.restype = ctypes.c_int
user32.IsWindowEnabled.argtypes = [wintypes.HWND]
user32.IsWindowEnabled.restype = wintypes.BOOL
user32.IsWindowVisible.argtypes = [wintypes.HWND]
user32.IsWindowVisible.restype = wintypes.BOOL
user32.PostMessageW.argtypes = [
    wintypes.HWND,
    wintypes.UINT,
    wintypes.WPARAM,
    wintypes.LPARAM,
]
user32.PostMessageW.restype = wintypes.BOOL
user32.SendMessageTimeoutW.argtypes = [
    wintypes.HWND,
    wintypes.UINT,
    wintypes.WPARAM,
    wintypes.LPARAM,
    wintypes.UINT,
    wintypes.UINT,
    ctypes.POINTER(ctypes.c_size_t),
]
user32.SendMessageTimeoutW.restype = wintypes.LPARAM


def child_pids(parent_pid: int) -> list[tuple[int, str]]:
    """Return (pid, exe_name) pairs for live processes whose parent is parent_pid."""
    snap = kernel32.CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)
    if snap in (None, INVALID_HANDLE_VALUE):
        raise ctypes.WinError(ctypes.get_last_error())
    children: list[tuple[int, str]] = []
    try:
        entry = PROCESSENTRY32W()
        entry.dwSize = ctypes.sizeof(PROCESSENTRY32W)
        if not kernel32.Process32FirstW(snap, ctypes.byref(entry)):
            return children
        while True:
            if entry.th32ParentProcessID == parent_pid:
                children.append((int(entry.th32ProcessID), str(entry.szExeFile)))
            if not kernel32.Process32NextW(snap, ctypes.byref(entry)):
                break
    finally:
        kernel32.CloseHandle(snap)
    return children


def class_name(hwnd: int) -> str:
    buf = ctypes.create_unicode_buffer(256)
    length = user32.GetClassNameW(hwnd, buf, len(buf))
    return buf.value[:length] if length > 0 else ""


def window_text(hwnd: int) -> str:
    length = ctypes.c_size_t(0)
    ok = user32.SendMessageTimeoutW(
        hwnd,
        WM_GETTEXTLENGTH,
        0,
        0,
        SMTO_ABORTIFHUNG,
        1000,
        ctypes.byref(length),
    )
    if not ok:
        return ""
    buf_len = length.value + 1
    buf = ctypes.create_unicode_buffer(buf_len)
    copied = ctypes.c_size_t(0)
    ok = user32.SendMessageTimeoutW(
        hwnd,
        WM_GETTEXT,
        buf_len,
        ctypes.addressof(buf),
        SMTO_ABORTIFHUNG,
        1000,
        ctypes.byref(copied),
    )
    if not ok:
        return ""
    return buf.value


def find_main_window(pid: int) -> int | None:
    found: list[int] = []

    def enum_cb(hwnd: int, _lparam: int) -> bool:
        win_pid = wintypes.DWORD(0)
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(win_pid))
        if win_pid.value == pid and class_name(hwnd) == WINDOW_CLASS:
            found.append(hwnd)
            return False
        return True

    cb = WNDENUMPROC(enum_cb)
    user32.EnumWindows(cb, 0)
    return found[0] if found else None


def find_status_control(hwnd: int) -> int | None:
    found: list[int] = []

    def child_cb(child: int, _lparam: int) -> bool:
        if class_name(child).lower() == "static" and user32.GetDlgCtrlID(child) == 0:
            found.append(child)
            return False
        return True

    cb = WNDENUMPROC(child_cb)
    user32.EnumChildWindows(hwnd, cb, 0)
    return found[0] if found else None


def post_command(hwnd: int, command_id: int) -> None:
    if not user32.PostMessageW(hwnd, WM_COMMAND, command_id, 0):
        raise ctypes.WinError(ctypes.get_last_error())


def post_close(hwnd: int) -> None:
    if not user32.PostMessageW(hwnd, WM_CLOSE, 0, 0):
        raise ctypes.WinError(ctypes.get_last_error())


def wait_until(
    predicate,
    *,
    timeout: float,
    description: str,
    proc: subprocess.Popen[bytes] | None = None,
    interval: float = 0.05,
):
    deadline = time.monotonic() + timeout
    while True:
        if proc is not None:
            rc = proc.poll()
            if rc is not None:
                raise AssertionError(
                    f"pi-freefall.exe exited unexpectedly with code {rc} while waiting for: {description}"
                )
        value = predicate()
        if value:
            return value
        if time.monotonic() >= deadline:
            raise TimeoutError(f"Timed out after {timeout:.1f}s waiting for: {description}")
        time.sleep(interval)


def build_env(config_dir: Path, guard_extension: Path) -> dict[str, str]:
    env = os.environ.copy()
    env["FREEFALL_CONFIG_DIR"] = str(config_dir)
    env["FREEFALL_GUARD_EXTENSION"] = str(guard_extension)

    return env


class WindowsSmokeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        if not EXE.is_file():
            raise FileNotFoundError(
                f"Compiled binary not found at {EXE}. Build it with `cargo build --locked` first."
            )
        if not GUARD_EXTENSION.is_file():
            raise FileNotFoundError(f"Guard extension not found at {GUARD_EXTENSION}.")

    def _spawn(self, env: dict[str, str]) -> subprocess.Popen[bytes]:
        return subprocess.Popen([str(EXE)], cwd=str(ROOT), env=env)

    def _cleanup_proc(self, proc: subprocess.Popen[bytes]) -> None:
        if proc.poll() is None:
            proc.kill()
        proc.wait(timeout=10)

    def _assert_clean_exit(self, hwnd: int, proc: subprocess.Popen[bytes]) -> None:
        post_command(hwnd, EXIT)
        self.assertEqual(proc.wait(timeout=10), 0)
        wait_until(
            lambda: len(child_pids(proc.pid)) == 0,
            timeout=3.0,
            description=f"zero surviving child processes for pid {proc.pid}",
        )
        self.assertEqual(child_pids(proc.pid), [])

    def test_drive_is_exclusive_until_owner_exits(self) -> None:
        def start_app():
            config = tempfile.TemporaryDirectory()
            self.addCleanup(config.cleanup)
            proc = self._spawn(build_env(Path(config.name), GUARD_EXTENSION))
            self.addCleanup(self._cleanup_proc, proc)
            hwnd = wait_until(
                lambda: find_main_window(proc.pid),
                timeout=15.0,
                description=f"PiFreefallWindow for pid {proc.pid}",
                proc=proc,
            )
            post_close(hwnd)
            status = wait_until(
                lambda: find_status_control(hwnd),
                timeout=5.0,
                description="status STATIC control",
                proc=proc,
            )

            def wait_for_mode(mode: str, *, refused: bool = False) -> None:
                def settled() -> bool:
                    if window_text(hwnd) != f"Pi Freefall [{mode}]":
                        return False
                    message = window_text(status)
                    submit = user32.GetDlgItem(hwnd, SUBMIT)
                    if not submit or not user32.IsWindowEnabled(submit):
                        return False
                    label = window_text(submit)
                    if refused and label == "再接続":
                        self.assertIn("別の Drive が実行中です", message)
                        return True
                    if label == "送信" and message.startswith("送信できます"):
                        self.assertFalse(refused, f"Second app reached {mode} while owner was active")
                        return True
                    return False

                wait_until(settled, timeout=35.0, description=f"{mode} for pid {proc.pid}", proc=proc)

            wait_for_mode("Guide")
            return proc, hwnd, wait_for_mode

        owner, owner_hwnd, wait_owner = start_app()
        post_command(owner_hwnd, MODE_DRIVE)
        wait_owner("Drive")

        second, second_hwnd, wait_second = start_app()
        post_command(second_hwnd, MODE_DRIVE)
        wait_second("Drive", refused=True)
        self._assert_clean_exit(owner_hwnd, owner)

        post_command(second_hwnd, SUBMIT)
        wait_second("Drive")
        self._assert_clean_exit(second_hwnd, second)

    def test_fails_closed_without_guard_status(self) -> None:
        with tempfile.TemporaryDirectory() as tmpdir:
            tmp_path = Path(tmpdir)
            config_dir = tmp_path / "config"
            config_dir.mkdir()
            empty_guard = tmp_path / "empty-guard.ts"
            empty_guard.write_text("export default function () {}\n", encoding="utf-8")

            proc = self._spawn(build_env(config_dir, empty_guard))
            try:
                hwnd = wait_until(
                    lambda: find_main_window(proc.pid),
                    timeout=15.0,
                    description="PiFreefallWindow for unguarded process",
                    proc=proc,
                )
                status_hwnd = wait_until(
                    lambda: find_status_control(hwnd),
                    timeout=5.0,
                    description="status STATIC control",
                    proc=proc,
                )
                submit_hwnd = wait_until(
                    lambda: user32.GetDlgItem(hwnd, SUBMIT) or None,
                    timeout=5.0,
                    description="SUBMIT button control",
                    proc=proc,
                )

                def check_failed_closed() -> bool:
                    status = window_text(status_hwnd)
                    self.assertFalse(
                        status.startswith("送信できます"),
                        f"Unguarded startup reached ready status: {status!r}",
                    )
                    submit = window_text(submit_hwnd)
                    return status == "Pi initialization failed" and submit == "再接続"

                wait_until(
                    check_failed_closed,
                    timeout=35.0,
                    description='status "Pi initialization failed" and SUBMIT "再接続"',
                    proc=proc,
                )
                self._assert_clean_exit(hwnd, proc)
            finally:
                self._cleanup_proc(proc)

    def test_guarded_startup_settings_mode_switch_hide_stop_and_clean_exit(self) -> None:
        with tempfile.TemporaryDirectory() as tmpdir:
            config_dir = Path(tmpdir) / "config"
            config_dir.mkdir()

            proc = self._spawn(build_env(config_dir, GUARD_EXTENSION))
            try:
                hwnd = wait_until(
                    lambda: find_main_window(proc.pid),
                    timeout=15.0,
                    description="PiFreefallWindow for guarded process",
                    proc=proc,
                )
                status_hwnd = wait_until(
                    lambda: find_status_control(hwnd),
                    timeout=5.0,
                    description="status STATIC control",
                    proc=proc,
                )
                submit_hwnd = wait_until(
                    lambda: user32.GetDlgItem(hwnd, SUBMIT) or None,
                    timeout=5.0,
                    description="SUBMIT button control",
                    proc=proc,
                )
                settings_hwnd = wait_until(
                    lambda: user32.GetDlgItem(hwnd, SETTINGS) or None,
                    timeout=5.0,
                    description="SETTINGS toggle button control",
                    proc=proc,
                )

                wait_until(
                    lambda: (
                        window_text(hwnd) == "Pi Freefall [Guide]"
                        and window_text(status_hwnd).startswith("送信できます")
                        and user32.IsWindowEnabled(submit_hwnd) != 0
                        and window_text(submit_hwnd) == "送信"
                    ),
                    timeout=35.0,
                    description='Guide ready state ("送信できます" and enabled "送信")',
                    proc=proc,
                )

                post_command(hwnd, SETTINGS)
                wait_until(
                    lambda: window_text(settings_hwnd) == "応答に戻る",
                    timeout=5.0,
                    description='SETTINGS toggle text "応答に戻る"',
                    proc=proc,
                )
                post_command(hwnd, SETTINGS)
                wait_until(
                    lambda: window_text(settings_hwnd) == "音声設定",
                    timeout=5.0,
                    description='SETTINGS toggle text "音声設定"',
                    proc=proc,
                )

                post_command(hwnd, MODE_DRY_RUN)
                wait_until(
                    lambda: (
                        window_text(hwnd) == "Pi Freefall [Dry-run]"
                        and window_text(status_hwnd).startswith("送信できます")
                        and user32.IsWindowEnabled(submit_hwnd) != 0
                    ),
                    timeout=35.0,
                    description='Dry-run ready state ("Pi Freefall [Dry-run]" and "送信できます")',
                    proc=proc,
                )

                post_close(hwnd)
                wait_until(
                    lambda: user32.IsWindowVisible(hwnd) == 0,
                    timeout=5.0,
                    description="window hidden after WM_CLOSE",
                    proc=proc,
                )
                post_command(hwnd, OPEN)
                wait_until(
                    lambda: user32.IsWindowVisible(hwnd) != 0,
                    timeout=5.0,
                    description="window visible after OPEN",
                    proc=proc,
                )

                post_command(hwnd, STOP)
                wait_until(
                    lambda: (
                        not window_text(status_hwnd).startswith("送信できます")
                        or user32.IsWindowEnabled(submit_hwnd) == 0
                    ),
                    timeout=5.0,
                    description="STOP transitions away from ready state",
                    proc=proc,
                )
                wait_until(
                    lambda: (
                        window_text(status_hwnd).startswith("送信できます")
                        and user32.IsWindowEnabled(submit_hwnd) != 0
                    ),
                    timeout=35.0,
                    description='STOP reconnects to ready state ("送信できます")',
                    proc=proc,
                )

                self._assert_clean_exit(hwnd, proc)
            finally:
                self._cleanup_proc(proc)


if __name__ == "__main__":
    unittest.main(verbosity=2)
