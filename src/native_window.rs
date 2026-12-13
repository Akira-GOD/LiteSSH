//! Windows-only shell. The web view never loads other sites, and its only IPC
//! capability is to send one of a fixed set of window-control events.
use super::{err, Res};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    platform::{run_return::EventLoopExtRunReturn, windows::WindowExtWindows},
    window::{ResizeDirection, Window, WindowBuilder},
};
use wry::{WebContext, WebViewBuilder, WebViewBuilderExtWindows};

enum Action {
    Drag,
    Resize(ResizeDirection),
    Minimize,
    ToggleMaximize,
    Close,
    CloseConfirmed,
    Ready,
}

fn action(message: &str) -> Option<Action> {
    use ResizeDirection::*;
    Some(match message {
        "ready" => Action::Ready,
        "drag" => Action::Drag,
        "minimize" => Action::Minimize,
        "maximize" => Action::ToggleMaximize,
        "close" => Action::Close,
        "close-confirmed" => Action::CloseConfirmed,
        "resize-n" => Action::Resize(North),
        "resize-s" => Action::Resize(South),
        "resize-e" => Action::Resize(East),
        "resize-w" => Action::Resize(West),
        "resize-ne" => Action::Resize(NorthEast),
        "resize-nw" => Action::Resize(NorthWest),
        "resize-se" => Action::Resize(SouthEast),
        "resize-sw" => Action::Resize(SouthWest),
        _ => return None,
    })
}

fn confirm_close(window: &Window) -> bool {
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hwnd: isize, text: *const u16, title: *const u16, kind: u32) -> i32;
    }
    let text: Vec<_> = "退出 LiteSSH 并断开全部连接？"
        .encode_utf16()
        .chain([0])
        .collect();
    let caption: Vec<_> = "LiteSSH".encode_utf16().chain([0]).collect();
    // MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2. IDYES is 6.
    (unsafe { MessageBoxW(window.hwnd(), text.as_ptr(), caption.as_ptr(), 0x124) }) == 6
}

pub(super) fn run(
    url: &str,
    profile: PathBuf,
    keep_running: impl Fn() -> bool,
    has_sessions: impl Fn() -> bool,
) -> Res<()> {
    wry::webview_version().map_err(|_| {
        err("未找到 Microsoft Edge WebView2 Runtime。请安装 Microsoft 官方 WebView2 Evergreen Runtime 后重试。")
    })?;
    let mut event_loop = EventLoopBuilder::<Action>::with_user_event().build();
    let window = WindowBuilder::new()
        .with_title("LiteSSH · 服务器工作台")
        .with_inner_size(LogicalSize::new(1240, 820))
        .with_min_inner_size(LogicalSize::new(760, 520))
        .with_decorations(false)
        .with_visible(false)
        .build(&event_loop)?;
    let proxy = event_loop.create_proxy();
    let root = url.split_once('#').map_or(url, |(root, _)| root);
    let initial = url.to_owned();
    let nav_root = root.to_owned();
    let ipc_root = root.to_owned();
    let mut context = WebContext::new(Some(profile));
    let webview = WebViewBuilder::with_web_context(&mut context)
        .with_url(url)
        .with_background_color((16, 21, 27, 255))
        .with_browser_accelerator_keys(false)
        .with_clipboard(true)
        .with_devtools(false)
        .with_new_window_req_handler(|_| false)
        .with_navigation_handler(move |candidate| candidate == nav_root || candidate == initial)
        .with_initialization_script("window.__litesshNativeWindow = true;")
        .with_ipc_handler(move |req| {
            // The UI removes the fragment immediately after extracting its token.
            if req.uri().to_string() == ipc_root {
                if let Some(event) = action(req.body()) {
                    let _ = proxy.send_event(event);
                }
            }
        })
        .build(&window)?;

    let mut maximized = window.is_maximized();
    let mut web_ui_ready = false;
    // Show only after the native WebView controller is ready.
    window.set_visible(true);
    event_loop.run_return(|event, _, flow| match event {
        Event::NewEvents(_) => {
            *flow = if keep_running() {
                ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(250))
            } else {
                ControlFlow::Exit
            };
        }
        Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        }
        | Event::UserEvent(Action::Close) => {
            let exit = if !has_sessions() {
                true
            } else if web_ui_ready
                && webview
                    .evaluate_script("window.__liteRequestWindowClose?.();")
                    .is_ok()
            {
                false // Wait for the explicit confirmation event from the UI.
            } else {
                confirm_close(&window)
            };
            if exit {
                *flow = ControlFlow::Exit;
            }
        }
        Event::UserEvent(Action::CloseConfirmed) if web_ui_ready => {
            *flow = ControlFlow::Exit;
        }
        Event::WindowEvent {
            event: WindowEvent::Resized(_),
            ..
        } => {
            let next = window.is_maximized();
            if next != maximized {
                maximized = next;
                let _ = webview
                    .evaluate_script(&format!("window.__liteWindowMaximized?.({maximized});"));
            }
        }
        Event::UserEvent(Action::Ready) => {
            web_ui_ready = true;
            let _ =
                webview.evaluate_script(&format!("window.__liteWindowMaximized?.({maximized});"));
        }
        Event::UserEvent(Action::Minimize) => window.set_minimized(true),
        Event::UserEvent(Action::ToggleMaximize) => window.set_maximized(!window.is_maximized()),
        Event::UserEvent(Action::Drag) => {
            let _ = window.drag_window();
        }
        Event::UserEvent(Action::Resize(direction)) => {
            if !window.is_maximized() {
                let _ = window.drag_resize_window(direction);
            }
        }
        _ => {}
    });
    drop(webview);
    Ok(())
}
