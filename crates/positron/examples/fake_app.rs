//! A stand-in for an Electron app, used only by the tests.
//!
//! fake_app [--on-close exit|hide|ask] [--helper] [--terminal] [--minimised] [--memory MiB]
//!
//! With --memory it fills that much and checks it again before it exits: code 0
//! means that every byte was intact. The window never takes focus. The program ends by itself after two minutes,
//! so a failed test cannot leave it running.

#![windows_subsystem = "windows"]

use std::process::{Command, Stdio};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, PostQuitMessage,
    RegisterClassW, SetWindowTextW, ShowWindow, MSG, SW_HIDE, SW_SHOWMINNOACTIVE,
    SW_SHOWNOACTIVATE, WM_CLOSE, WM_DESTROY, WNDCLASSW, WS_EX_NOACTIVATE, WS_OVERLAPPEDWINDOW,
};

#[no_mangle]
pub extern "C" fn napi_create_function() {}

static ON_CLOSE: AtomicU8 = AtomicU8::new(0);

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// Different in every page, but as easy to compress as an ordinary app's memory.
fn pattern(index: usize) -> u64 {
    (index / 512) as u64 * 0x9e37 + index as u64 % 7
}

unsafe extern "system" fn window_proc(w: HWND, message: u32, a: WPARAM, b: LPARAM) -> LRESULT {
    // SAFETY: acts only on this program's own window with live strings.
    unsafe {
        match (message, ON_CLOSE.load(Ordering::Relaxed)) {
            (WM_CLOSE, 1) => {
                ShowWindow(w, SW_HIDE);
                0
            }
            (WM_CLOSE, 2) => {
                SetWindowTextW(w, wide("Save your changes?").as_ptr());
                0
            }
            (WM_DESTROY, _) => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(w, message, a, b),
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |name: &str| args.iter().any(|a| a == name);
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(120));
        std::process::exit(9);
    });
    if has("--renderer") {
        // Like a renderer, live until the main process goes away.
        let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
        return;
    }
    let value = |name: &str| args.iter().position(|a| a == name).map(|i| args[i + 1].as_str());
    let words = value("--memory").map_or(0, |mib| mib.parse::<usize>().unwrap() << 17);
    let memory: Vec<u64> = (0..words).map(pattern).collect();
    let on_close = value("--on-close");
    ON_CLOSE.store(
        match on_close {
            Some("hide") => 1,
            Some("ask") => 2,
            _ => 0,
        },
        Ordering::Relaxed,
    );
    let mut children = Vec::new();
    if has("--helper") {
        let own = std::env::current_exe().unwrap();
        children.push(Command::new(own).arg("--renderer").stdin(Stdio::piped()).spawn().unwrap());
    }
    if has("--terminal") {
        // Waits for input that never comes, then ends with the pipe.
        let mut terminal = Command::new("cmd.exe");
        terminal.args(["/d", "/q", "/k"]).stdin(Stdio::piped()).stdout(Stdio::null());
        children.push(terminal.spawn().unwrap());
    }

    let class = wide("Chrome_WidgetWin_1");
    let title = wide("Fake app – draft & notes");
    // SAFETY: standard window setup with live, null-terminated strings.
    unsafe {
        let instance = GetModuleHandleW(null());
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..Default::default()
        });
        let window = CreateWindowExW(
            WS_EX_NOACTIVATE,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            40,
            40,
            320,
            120,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        ShowWindow(window, if has("--minimised") { SW_SHOWMINNOACTIVE } else { SW_SHOWNOACTIVATE });
        let mut message = MSG::default();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&message);
        }
    }
    drop(children);
    let intact = std::hint::black_box(&memory).iter().enumerate().all(|(i, &w)| w == pattern(i));
    std::process::exit(if intact { 0 } else { 8 });
}
