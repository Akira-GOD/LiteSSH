#![cfg_attr(windows, windows_subsystem = "windows")]
#[allow(dead_code)]
#[path = "main.rs"]
mod core_app;

fn main() {
    if let Some(code) = core_app::proxy_helper_mode() {
        std::process::exit(i32::from(code));
    }
    if let Some(code) = core_app::gui::askpass_mode() {
        std::process::exit(code);
    }
    if let Err(e) = core_app::gui::run_update_helper().unwrap_or_else(core_app::gui::start) {
        let message = format!("LiteSSH 桌面版无法启动：{e}");
        eprintln!("{message}");
        #[cfg(windows)]
        {
            #[link(name = "user32")]
            extern "system" {
                fn MessageBoxW(hwnd: isize, text: *const u16, title: *const u16, kind: u32) -> i32;
            }
            let msg: Vec<u16> = message.encode_utf16().chain([0]).collect();
            let title: Vec<u16> = "LiteSSH".encode_utf16().chain([0]).collect();
            unsafe {
                MessageBoxW(0, msg.as_ptr(), title.as_ptr(), 0x10);
            }
        }
        std::process::exit(1);
    }
}
