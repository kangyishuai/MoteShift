use crate::{
    media::{Media, Reply},
    session::Session,
};
use moteshift::storage::{Result, Store};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::window::{Window, WindowBuilder};
use tray_icon::{
    TrayIcon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuItem},
};
use wry::{WebView, WebViewBuilder};

const HTML: &str = include_str!("../ui/index.html");
const CSS: &str = include_str!("../ui/style.css");
const SCRIPT: &str = concat!(
    include_str!("../ui/icons.js"),
    "\n",
    include_str!("../ui/segments.js"),
    "\n",
    include_str!("../ui/media.js"),
    "\n",
    include_str!("../ui/peer.js"),
    "\n",
    include_str!("../ui/tasks.js"),
    "\n",
    include_str!("../ui/app.js")
);

enum Message {
    Menu(String),
    Browser(u64, String, Arc<std::sync::atomic::AtomicUsize>),
    Native(String),
    Media(Reply),
    Inbox(crate::inbox::Completion),
    Peer(Box<crate::peer::Envelope>),
}

struct View {
    web: WebView,
    window: Window,
    generation: u64,
}

fn data_path(testing: bool) -> Result<PathBuf> {
    if testing {
        return Ok(std::env::temp_dir().join(format!(
            "moteshift-selftest-{}",
            moteshift::storage::local_ref()?
        )));
    }
    #[cfg(target_os = "macos")]
    let base = PathBuf::from(std::env::var_os("HOME").ok_or("没有用户主目录")?)
        .join("Library/Application Support");
    #[cfg(target_os = "windows")]
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("用户数据目录不可用")?);
    if !base.is_absolute() {
        return Err("用户目录必须是绝对路径");
    }
    Ok(base.join("MoteShift"))
}

fn open_view(
    target: &EventLoopWindowTarget<Message>,
    proxy: EventLoopProxy<Message>,
    generation: u64,
    testing: bool,
) -> Result<View> {
    let mut builder = WindowBuilder::new()
        .with_title("轻遥  ·  MoteShift")
        .with_inner_size(LogicalSize::new(1110., 760.))
        .with_min_inner_size(LogicalSize::new(570., 520.))
        .with_visible(false);
    if testing {
        builder = builder.with_focused(false);
    }
    let window = builder.build(target).map_err(|_| "无法启动窗口")?;
    if let Some(monitor) = window.current_monitor() {
        let p = monitor.position();
        let m = monitor.size();
        let w = window.outer_size();
        window.set_outer_position(tao::dpi::PhysicalPosition::new(
            p.x + (m.width.saturating_sub(w.width) / 2) as i32,
            p.y + (m.height.saturating_sub(w.height) / 2) as i32,
        ));
    }
    let mut script = SCRIPT.to_string();
    if testing {
        script.push('\n');
        script.push_str(include_str!("../ui/selftest.js"));
    }
    let content = HTML
        .replace("/*MOTE_STYLE*/", CSS)
        .replace("/*MOTE_APP*/", &script);
    let pending = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    #[cfg(target_os = "macos")]
    let builder = WebViewBuilder::new()
        .with_html(content)
        .with_navigation_handler(|url| {
            matches!(
                url.as_str(),
                "about:blank" | "about:srcdoc" | "about:blank#page"
            )
        });
    #[cfg(windows)]
    let builder = {
        use std::borrow::Cow;
        use wry::WebViewBuilderExtWindows;
        // Give WebView2 a concrete document URL. Wry intercepts this private
        // scheme in-process. There is no filesystem root or HTTP listener.
        WebViewBuilder::new()
            .with_https_scheme(true)
            .with_custom_protocol("moteshift".into(), move |_, request| {
                let ok = request.method() == wry::http::Method::GET
                    && request.uri().host() == Some("localhost")
                    && request.uri().path() == "/index.html"
                    && request.uri().query().is_none();
                if testing {
                    eprintln!("WebView2 embedded document accepted={ok}");
                }
                let body: Cow<'static, [u8]> = if ok {
                    Cow::Owned(content.as_bytes().to_vec())
                } else {
                    Cow::Borrowed(b"")
                };
                wry::http::Response::builder()
                    .status(if ok { 200 } else { 404 })
                    .header("content-type", "text/html; charset=utf-8")
                    .header("cache-control", "no-store")
                    .header("x-content-type-options", "nosniff")
                    .body(body)
                    .unwrap_or_else(|_| wry::http::Response::new(Cow::Owned(Vec::new())))
            })
            .with_url("moteshift://localhost/index.html")
            .with_navigation_handler(move |url| {
                let ok = matches!(
                    url.as_str(),
                    "https://moteshift.localhost/index.html"
                        | "https://moteshift.localhost/index.html#page"
                );
                if testing {
                    eprintln!("WebView2 navigation accepted={ok}");
                }
                ok
            })
    };
    let web = builder
        .with_incognito(true)
        .with_devtools(false)
        .with_on_page_load_handler(move |phase, _| {
            if testing {
                eprintln!(
                    "Desktop view load finished={}",
                    matches!(phase, wry::PageLoadEvent::Finished)
                );
            }
        })
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_permission_handler(|_| wry::PermissionResponse::Deny)
        .with_ipc_handler(move |request| {
            #[cfg(windows)]
            if request.uri().scheme_str() != Some("https")
                || request.uri().host() != Some("moteshift.localhost")
                || request.uri().path() != "/index.html"
                || request.uri().query().is_some()
                || request.uri().port().is_some()
            {
                if testing {
                    eprintln!("Rejected unexpected view source");
                }
                return;
            }
            use std::sync::atomic::Ordering::Relaxed;
            let n = pending.load(Relaxed);
            let urgent = n >= 64
                && request.body().len() <= 2048
                && serde_json::from_str::<Value>(request.body()).is_ok_and(|r| {
                    matches!(
                        r["type"].as_str(),
                        Some(
                            "lock"
                                | "private"
                                | "emergency"
                                | "voice_cancel"
                                | "voice_discard"
                                | "speech_stop"
                                | "peer_stop"
                                | "task_abort"
                                | "vault_remove"
                        )
                    )
                });
            if request.body().len() <= 524288 && (n < 64 || urgent && n < 72) {
                pending.fetch_add(1, Relaxed);
                if proxy
                    .send_event(Message::Browser(
                        generation,
                        request.into_body(),
                        pending.clone(),
                    ))
                    .is_err()
                {
                    pending.fetch_sub(1, Relaxed);
                }
            }
        })
        .build(&window)
        .map_err(|_| "无法加载系统网页组件，请检查 WebView2 或 WebKit")?;
    if !testing {
        window.set_visible(true);
        window.set_focus();
    }
    Ok(View {
        web,
        window,
        generation,
    })
}

fn tray(proxy: EventLoopProxy<Message>) -> Result<TrayIcon> {
    let menu = Menu::new();
    for (id, title) in [
        ("home", "打开轻遥"),
        ("windows", "切换窗口"),
        ("voice", "语音草稿"),
        ("agents", "助手待办"),
        ("remote", "练习按键"),
        ("lock", "锁定轻遥"),
        ("emergency", "停止当前操作"),
        ("settings", "设置"),
        ("quit", "退出轻遥"),
    ] {
        menu.append(&MenuItem::with_id(id, title, true, None))
            .map_err(|_| "菜单创建失败")?;
    }
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let _ = proxy.send_event(Message::Menu(event.id.0));
    })));
    let mut pixels = Vec::new();
    for y in 0..44 {
        for x in 0..44 {
            let a = (2 * x - 43i32).abs();
            let b = (2 * y - 43i32).abs();
            let radius = a * a + b * b;
            let on = radius <= 121 || ((880..=1550).contains(&radius) && a > 3 && b > 3);
            pixels.extend_from_slice(&[0, 149, 127, if on { 255u8 } else { 0 }]);
        }
    }
    let icon = tray_icon::Icon::from_rgba(pixels, 44, 44).map_err(|_| "托盘图标无效")?;
    let builder = TrayIconBuilder::new()
        .with_tooltip("轻遥 · 本机")
        .with_menu(Box::new(menu));
    #[cfg(windows)]
    let builder = builder.with_icon(icon);
    #[cfg(target_os = "macos")]
    let builder = builder.with_icon_templated(icon);
    builder.build().map_err(|_| "托盘不可用")
}

fn tell(view: &Option<View>, event: Value) {
    if let Some(v) = view {
        let _ = v
            .web
            .evaluate_script(&format!("window.moteReceive?.({event})"));
    }
}

pub fn launch() -> Result<()> {
    let mode = std::env::args().nth(1);
    if mode.as_deref() == Some("--native-test") {
        moteshift_platform::listen(|_| {});
        if crate::session::native(json!({"type":"ping"}))?["ok"] != true {
            return Err("原生往返失败");
        }
        println!("Native platform: JSON round trip, no device operation");
        return Ok(());
    }
    let testing = mode.as_deref() == Some("--self-test");
    let dir = data_path(testing)?;
    let db = Store::open(&dir)?;
    let lock_path = dir.join("session.lock");
    if lock_path.is_symlink() {
        return Err("工作区锁文件无效");
    }
    let single = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|_| "不能打开工作区锁")?;
    single
        .try_lock()
        .map_err(|_| "轻遥已经运行，请从菜单栏或托盘打开")?;
    let mut guard = Some(single);
    let mut owned_session = Some(Session::new(db, testing)?);
    let event_loop = EventLoopBuilder::<Message>::with_user_event().build();
    #[cfg(target_os = "macos")]
    let mut event_loop = event_loop;
    #[cfg(target_os = "macos")]
    {
        use tao::platform::macos::EventLoopExtMacOS;
        event_loop.set_activate_ignoring_other_apps(false);
    }
    let proxy = event_loop.create_proxy();
    let native = proxy.clone();
    moteshift_platform::listen(move |event| {
        let _ = native.send_event(Message::Native(event));
    });
    if testing && crate::session::native(json!({"type":"ping"}))?["ok"] != true {
        return Err("系统通信自测失败");
    }
    let mut menu = None;
    let mut view = None;
    let mut generation = 0;
    let mut opening = String::from("home");
    let mut media = Media::default();
    let mut peer = crate::peer::Peer::default();
    let mut inbox = crate::inbox::Inbox::default();
    let deadline = Instant::now() + Duration::from_secs(40);
    let mut outcome = 1;
    event_loop.run(move |event, target, flow| {
        *flow = if testing {
            ControlFlow::WaitUntil(deadline)
        } else {
            ControlFlow::Wait
        };
        if matches!(event, Event::LoopDestroyed) {
            inbox.invalidate();
            peer.stop(true);
            view.take();
            menu.take();
            if let Some(s) = owned_session.as_ref() {
                media.stop(s, true);
            }
            owned_session.take();
            guard.take();
            if testing {
                let _ = std::fs::remove_dir_all(&dir);
                std::process::exit(outcome);
            }
            return;
        }
        let Some(session) = owned_session.as_mut() else {
            return;
        };
        if testing && Instant::now() >= deadline {
            eprintln!("Desktop view self-test timed out");
            *flow = ControlFlow::ExitWithCode(1);
            return;
        }
        let task_proxy = proxy.clone();
        let complete = move |result| {
            let _ = task_proxy.send_event(Message::Media(result));
        };
        if let Some(until) = media.deadline() {
            if Instant::now() >= until {
                media.expire(session);
                tell(&view, media.state());
            }
            if !testing && let Some(next) = media.deadline() {
                *flow = ControlFlow::WaitUntil(next);
            }
        }
        let display = |view: &mut Option<View>, generation: &mut u64| {
            if let Some(v) = view {
                v.window.set_minimized(false);
                v.window.set_visible(true);
                v.window.set_focus();
            } else {
                *generation += 1;
                *view = open_view(target, proxy.clone(), *generation, testing).ok();
            }
        };
        match event {
            Event::NewEvents(StartCause::Init) => {
                if !testing {
                    menu = tray(proxy.clone()).ok();
                }
                display(&mut view, &mut generation);
                if view.is_none() {
                    *flow = ControlFlow::ExitWithCode(1);
                }
            }
            Event::WindowEvent {
                window_id,
                event: WindowEvent::Focused(false),
                ..
            } if view.as_ref().is_some_and(|v| v.window.id() == window_id) => {
                inbox.invalidate();
                if peer.deadline().is_some() {
                    peer.stop(false);
                    tell(&view, peer.state());
                }
                media.close_group();
                if media.needs_foreground() {
                    media.stop(session, session.no_retention());
                    tell(&view, media.state());
                }
                if session.no_retention() {
                    session.clear_draft();
                    tell(
                        &view,
                        json!({"type":"draftWiped","edit":session.edit.to_string()}),
                    );
                }
            }
            Event::WindowEvent {
                window_id,
                event: WindowEvent::CloseRequested,
                ..
            } if view.as_ref().is_some_and(|v| v.window.id() == window_id) => {
                media.stop(session, session.no_retention());
                peer.stop(true);
                session.end_view();
                inbox.invalidate();
                view.take();
                if menu.is_none() {
                    *flow = ControlFlow::Exit;
                }
            }
            #[cfg(target_os = "macos")]
            Event::Reopen { .. } if !testing => display(&mut view, &mut generation),
            Event::UserEvent(Message::Menu(id)) => {
                inbox.invalidate();
                peer.stop(true);
                tell(&view, peer.state());
                if id == "quit" {
                    *flow = ControlFlow::Exit;
                    return;
                }
                if matches!(id.as_str(), "emergency" | "lock") {
                    if id == "lock" {
                        tell(&view, json!({"type":"mask"}));
                    }
                    media.stop(session, session.no_retention());
                    let _ = session.handle(&json!({"type":id}));
                    tell(&view, json!({"type":"refresh","message":"已停止当前操作"}));
                } else {
                    opening = id;
                    let existing = view.is_some();
                    display(&mut view, &mut generation);
                    if existing {
                        tell(&view, json!({"type":"page","page":opening}));
                    }
                }
            }
            Event::UserEvent(Message::Browser(epoch, msg, pending))
                if view.as_ref().is_some_and(|v| v.generation == epoch) =>
            {
                pending.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
                let Ok(request) = serde_json::from_str::<Value>(&msg) else {
                    return;
                };
                if testing&&let Some(n)=request["seq"].as_u64(){eprintln!("Offline IPC step {n}");}
                let Some(seq) = request["seq"].as_u64() else {
                    return;
                };
                if testing && request["type"]=="failed_test"{
                    eprintln!("Offline WebView check failed at {}",request["step"].as_str()
                        .filter(|s|s.len()<64&&s.bytes().all(|x|x.is_ascii_alphanumeric()||x==b'-'||x==b'_')).unwrap_or("ipc"));
                    *flow=ControlFlow::ExitWithCode(1);return;
                }
                if request["type"] == "mounted" {
                    if testing && request["ready"] == true {
                        println!(
                            "MoteShift desktop self-test: pages, IPC, editor, commands, tasks, privacy, lock"
                        );
                        outcome = 0;
                        *flow = ControlFlow::Exit;
                    }
                    return;
                }
                let sender = proxy.clone();
                let before = peer.deadline().is_some();
                let forward = proxy.clone();
                let result = (|| {
                    if let Some(value) = peer.handle(
                        session,
                        &request,
                        Arc::new(move |env| {
                            let _ = forward.send_event(Message::Peer(Box::new(env)));
                        }),
                        media.capturing(),
                    )? {
                        return Ok(value);
                    }
                    if let Some(value) = inbox.handle(session, &request, &dir, move |answer| {
                        let _ = sender.send_event(Message::Inbox(answer));
                    })? {
                        return Ok(value);
                    }
                    if let Some(value) = media.handle(session, &request, complete)? {
                        return Ok(value);
                    }
                    session.handle(&request)
                })();
                if let Ok(result) = &result
                    && request["type"] == "peer_adopt"
                    && result.is_object()
                {
                    media.close_group();
                }
                if before && peer.deadline().is_none() {
                    tell(&view, peer.state());
                }
                let event = match result {
                    Ok(data) => json!({"seq":seq,"data":data,"page":opening}),
                    Err(reason) => json!({"seq":seq,"error":reason}),
                };
                tell(&view, event);
            }
            Event::UserEvent(Message::Peer(env)) => {
                if let Some(value) = peer.event(session, *env)
                    && !session.private_context()
                {
                    tell(&view, value);
                }
            }
            Event::UserEvent(Message::Inbox(reply)) => {
                let message = inbox.receive(reply);
                if !session.locked && !session.no_retention() {
                    tell(&view, json!({"type":"tasksRefresh","message":message}));
                }
            }
            Event::UserEvent(Message::Media(reply)) => {
                media.complete(session, reply);
                if !session.locked && !session.no_retention() {
                    tell(&view, media.state());
                    if let Some(next) = media.deadline() {
                        *flow = ControlFlow::WaitUntil(next);
                    }
                }
            }
            Event::UserEvent(Message::Native(raw)) => {
                if let Ok(msg) = serde_json::from_str::<Value>(&raw) {
                    match media.native_event(session, &msg, complete) {
                        Ok(true) => tell(&view, media.state()),
                        Err(message) => {
                            tell(&view, media.state());
                            tell(&view, json!({"type":"error","message":message}));
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        if peer.expire() {
            tell(&view, peer.state());
        }
        if !testing
            && !matches!(flow, ControlFlow::ExitWithCode(_))
            && let Some(until) = peer.deadline().into_iter().chain(media.deadline()).min()
        {
            *flow = ControlFlow::WaitUntil(until);
        }
    })
}
