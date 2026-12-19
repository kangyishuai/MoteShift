use crate::{
    compact::{Outcome, Panel},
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
    include_str!("../ui/selection.js"),
    "\n",
    include_str!("../ui/navigation.js"),
    "\n",
    include_str!("../ui/cable.js"),
    "\n",
    include_str!("../ui/pointer.js"),
    "\n",
    include_str!("../ui/players.js"),
    "\n",
    include_str!("../ui/routines.js"),
    "\n",
    include_str!("../ui/layers.js"),
    "\n",
    include_str!("../ui/keys.js"),
    "\n",
    include_str!("../ui/segments.js"),
    "\n",
    include_str!("../ui/services.js"),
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
    Compact(u64, u64, u64),
    Key(crate::keys::KeyEvent),
    Browser(u64, String, Arc<std::sync::atomic::AtomicUsize>, u64, u64),
    Native(String),
    Media(Reply),
    Inbox(crate::inbox::Completion),
    Peer(Box<crate::peer::Envelope>),
}

struct View {
    web: WebView,
    window: Window,
    generation: u64,
    closed: Arc<std::sync::atomic::AtomicU64>,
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
    proxy: Arc<EventLoopProxy<Message>>,
    generation: u64,
    testing: bool,
    barrier: crate::actions::Signal,
    audio_guard: crate::cable::Feed,
    service_gate: crate::media::Gate,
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
    let closed = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let stop_run = closed.clone();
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
            // A close may arrive during native startup. Revoke even before
            // dispatch, independently of the ordinary queue capacity.
            let stop = request.body().len() <= 1024
                && serde_json::from_str::<Value>(request.body()).is_ok_and(|r| {
                    if r["type"] == "practice_stop"
                        && let Some(id) = r["run"].as_u64()
                    {
                        return stop_run.fetch_max(id, std::sync::atomic::Ordering::AcqRel) < id;
                    }
                    false
                });
            if request.body().len() <= 2048
                && serde_json::from_str::<Value>(request.body()).is_ok_and(|r| {
                    matches!(
                        r["type"].as_str(),
                        Some("routine_stop" | "cable_stop" | "lock" | "private" | "emergency")
                    )
                })
            {
                barrier.cancel();
                audio_guard.revoke();
            }
            if request.body().len() <= 524288
                && let Ok(r) = serde_json::from_str::<Value>(request.body())
            {
                service_gate.incoming(&r);
            }
            let service_epoch = service_gate.epoch();
            let entered = barrier.current();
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
                                | "service_stop"
                                | "cable_stop"
                                | "pointer_stop"
                                | "player_stop"
                                | "routine_stop"
                                | "practice_stop"
                                | "peer_stop"
                                | "task_abort"
                                | "vault_remove"
                        )
                    )
                });
            if request.body().len() <= 524288 && (stop || n < 64 || urgent && n < 72) {
                pending.fetch_add(1, Relaxed);
                if proxy
                    .send_event(Message::Browser(
                        generation,
                        request.into_body(),
                        pending.clone(),
                        entered,
                        service_epoch,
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
        closed,
    })
}

fn tray(
    proxy: Arc<EventLoopProxy<Message>>,
    barrier: crate::actions::Signal,
    audio_guard: crate::cable::Feed,
    service_gate: crate::media::Gate,
) -> Result<TrayIcon> {
    let menu = Menu::new();
    for (id, title) in [
        ("home", "打开轻遥"),
        ("compact", "前台轻面板"),
        ("windows", "切换窗口"),
        ("voice", "语音草稿"),
        ("cable", "声音转接"),
        ("agents", "助手待办"),
        ("routines", "快捷操作"),
        ("players", "媒体控制"),
        ("pointer", "指针与窗口"),
        ("remote", "练习按键"),
        ("lock", "锁定轻遥"),
        ("unlock", "解除口袋锁"),
        ("emergency", "停止当前操作"),
        ("settings", "设置"),
        ("quit", "退出轻遥"),
    ] {
        menu.append(&MenuItem::with_id(id, title, true, None))
            .map_err(|_| "菜单创建失败")?;
    }
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        barrier.cancel();
        audio_guard.revoke();
        if matches!(event.id.0.as_str(), "emergency" | "lock" | "quit") {
            service_gate.revoke();
        }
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
    let mut trial = if mode.as_deref() == Some("--cycle-test") {
        Some(crate::idle::Trial::new(std::env::args().nth(2))?)
    } else {
        None
    };
    let testing = mode.as_deref() == Some("--self-test") || trial.is_some();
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
    // Creating a Tao proxy registers and wakes a native run-loop source on
    // macOS. Share one proxy across callbacks, including idle dispatches.
    let proxy = Arc::new(event_loop.create_proxy());
    let native = proxy.clone();
    let mut panel: Option<Panel> = None;
    let mut cable = crate::cable::Cable::default();
    let guard_input = cable.feed.clone();
    let audio_guard = guard_input.clone();
    let mut actions = crate::actions::Actions::default();
    let barrier = actions.control.clone();
    let mut media = Media::default();
    let service_gate = media.gate.clone();
    let stop_services = service_gate.clone();
    let stop_actions = barrier.clone();
    moteshift_platform::listen(move |event| {
        if event.len() < 100
            && event.contains("powerPause")
            && serde_json::from_str::<Value>(&event).is_ok_and(|r| r["type"] == "powerPause")
        {
            stop_services.revoke();
            stop_actions.cancel();
            guard_input.revoke();
            let _ = native.send_event(Message::Menu("lock".into()));
            return;
        }
        if guard_input.route(&event) {
            return;
        }
        let _ = native.send_event(Message::Native(event));
    });
    if testing && crate::session::native(json!({"type":"ping"}))?["ok"] != true {
        return Err("系统通信自测失败");
    }
    let mut menu = None;
    let mut view: Option<View> = None;
    let mut generation = 0;
    let mut opening = String::from("home");
    let mut players = crate::players::Players::default();
    let mut pointer = crate::pointer::Pointer::default();
    let mut keys = crate::keys::Keys::default();
    if !testing {
        let keys_proxy = proxy.clone();
        let hot_stop = barrier.clone();
        let stop_feed = audio_guard.clone();
        let service_stop = service_gate.clone();
        keys.listen(move |e| {
            if e.is_emergency() {
                service_stop.revoke();
            }
            hot_stop.cancel();
            stop_feed.revoke();
            let _ = keys_proxy.send_event(Message::Key(e));
        });
    }
    let mut peer = crate::peer::Peer::default();
    let mut inbox = crate::inbox::Inbox::default();
    let deadline = trial.as_ref().map_or_else(
        || Instant::now() + Duration::from_secs(40),
        crate::idle::Trial::deadline,
    );
    let mut outcome = 1;
    event_loop.run(move |event, target, flow| {
        *flow = if testing {
            ControlFlow::WaitUntil(trial.as_ref().and_then(crate::idle::Trial::next).unwrap_or(deadline))
        } else {
            ControlFlow::Wait
        };
        if matches!(event, Event::LoopDestroyed) {
            actions.stop(true);
            inbox.invalidate();
            peer.stop(true);
            panel.take();
            if !testing {let _=crate::session::native(json!({"type":"watchPower","on":false}));}
            view.take();
            menu.take();
            if let Some(s) = owned_session.as_ref() {
                cable.stop(s,"退出");
                pointer.stop(s,"退出");
                players.stop(s,"退出");
                keys.stop(s,"退出");
                let _=keys.disable();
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
        if let Some(v)=view.as_ref() && keys.matches(v.closed.load(std::sync::atomic::Ordering::Acquire))
            && let Some(result)=keys.stop(session,"练习已经结束"){
            tell(&view,result);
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
                *view = open_view(target, proxy.clone(), *generation, testing,barrier.clone(),audio_guard.clone(),service_gate.clone()).ok();
            }
        };
        if let Some(t)=trial.as_mut(){
            use crate::idle::Step;
            match t.advance(Instant::now()){
                Ok(Step::Open)=>{
                    display(&mut view,&mut generation);
                    if view.is_none(){*flow=ControlFlow::ExitWithCode(1);}
                    else{*flow=ControlFlow::WaitUntil(deadline);}
                    return;
                }
                Ok(Step::Done)=>{outcome=0;*flow=ControlFlow::Exit;return;}
                Err(_)=>{*flow=ControlFlow::ExitWithCode(1);return;}
                Ok(Step::Wait)=>if let Some(tick)=t.next(){*flow=ControlFlow::WaitUntil(tick);},
            }
        }
        // Translate only a fully released, current foreground choice. Keep
        // the old WebView generation out of every path through this window.
        let compact_event=match (&event,panel.as_mut()){
            (Event::WindowEvent{window_id,event,..},Some(p)) if *window_id==p.id()=>p.event(event),
            (Event::UserEvent(Message::Native(raw)),Some(p)) if raw.len()<512&&raw.contains("compactPick")=>
                serde_json::from_str::<Value>(raw).map_or(Outcome::Stay,|r|p.click(&r)),
            _=>Outcome::Stay,
        };
        let wait_offer=match &event{
            Event::UserEvent(Message::Compact(_,guard,seconds)) if *seconds!=0=>Some((*seconds,*guard)),
            _=>None
        };
        let handoff=matches!(compact_event,Outcome::Open("voice"))&&panel.as_ref().is_some_and(Panel::standby_panel);
        let event=match compact_event {
            Outcome::Arm=>{
                if let Some(p)=panel.as_mut()&&p.arm(&mut media,session).is_err(){
                    p.cancel(&mut media,session);panel.take();
                }
                Event::MainEventsCleared
            }
            Outcome::Close=>{if let Some(mut p)=panel.take(){p.cancel(&mut media,session);}Event::MainEventsCleared}
            Outcome::Open(page) if !session.private_context()=>Event::UserEvent(Message::Menu(page.into())),
            _=>event,
        };
        let event=match event{
            Event::UserEvent(Message::Compact(epoch,guard,_)) if epoch==generation&&guard==service_gate.epoch()
                &&view.is_some()&&session.call(json!({"type":"foreground"})).is_ok_and(|r|r["active"]==true)=>
                Event::UserEvent(Message::Menu("compact".into())) ,
            Event::UserEvent(Message::Key(raw))=>match keys.hot(raw,session){
                Some("emergency")=>Event::UserEvent(Message::Menu("emergency".into())),
                Some("home") if !media.capturing() && peer.deadline().is_none()=>{
                    keys.capture_context(session);
                    let context=keys.profile();
                    if context["profile"]["private"]==true{
                        inbox.invalidate();peer.stop(true);media.stop(session,true);
                        tell(&view,json!({"type":"mask"}));
                        let _=session.handle(&json!({"type":"private","enabled":true}));
                        tell(&view,json!({"type":"refresh","message":"来源在私密清单中，已进入隐私模式"}));
                    }
                    tell(&view,context);
                    Event::UserEvent(Message::Menu("home".into()))
                },
                _=>Event::MainEventsCleared,
            },
            other=>other
        };
        match event {
            Event::NewEvents(StartCause::Init) => {
                if !testing {
                    session.monitored=crate::session::native(json!({"type":"watchPower","on":true})).is_ok_and(|v|v["ok"]==true);
                    menu = tray(proxy.clone(),barrier.clone(),audio_guard.clone(),service_gate.clone()).ok();
                    if !session.monitored&&let Some(icon)=&menu{
                        let _=icon.set_tooltip(Some("轻遥 · 会话保护未就绪，请手动锁定"));
                    }
                    if session.monitored&&menu.is_some()&&mode.as_deref()==Some("--tray"){return;}
                } else {
                    if let Some(t)=trial.as_ref() && t.sample("baseline").is_err(){*flow=ControlFlow::ExitWithCode(1);return;}
                    for scale in [90,100,200]{
                        if let Err(e)=Panel::open(target,scale,false).and_then(|mut p|p.verify()){
                            eprintln!("Hidden compact panel check failed: {e}");
                            *flow=ControlFlow::ExitWithCode(1);
                            return;
                        }
                    }
                    eprintln!("Native compact panel: 3 sizes, 5 destinations, no focus or hardware");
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
                service_gate.revoke();
                if let Some(report)=cable.stop(session,"窗口已失焦，已停止转接"){tell(&view,report);}
                if let Some(report)=pointer.stop(session,"已失焦，停止指针控制"){tell(&view,report);}
                if let Some(report)=players.stop(session,"失焦已断开，请在原播放器核对"){tell(&view,report);}
                if let Some(report)=actions.stop(false){tell(&view,report);}
                session.cancel_unlock();
                inbox.invalidate();
                keys.forget_context();tell(&view,keys.profile());
                if let Some(report)=keys.stop(session,"窗口失焦，已停止观察"){tell(&view,report);}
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
                service_gate.revoke();
                media.stop(session, session.no_retention());
                keys.stop(session,"窗口关闭，已停止观察");
                peer.stop(true);
                keys.forget_context();
                actions.stop(true);
                cable.stop(session,"窗口关闭");
                pointer.stop(session,"窗口关闭");
                players.stop(session,"窗口关闭");
                session.end_view();
                inbox.invalidate();
                view.take();
                if menu.is_none() {
                    *flow = ControlFlow::Exit;
                }
            }
            #[cfg(target_os = "macos")]
            Event::Reopen { .. } if !testing => {
                if panel.as_ref().is_some_and(Panel::standby_panel)&&let Some(mut p)=panel.take(){p.cancel(&mut media,session);}
                display(&mut view, &mut generation);
                if view.is_some(){panel.take();}else if let Some(p)=panel.as_mut(){p.warn();}
            },
            Event::UserEvent(Message::Menu(id)) => {
                if !handoff && panel.as_ref().is_some_and(Panel::standby_panel)&&let Some(mut p)=panel.take(){
                    p.cancel(&mut media,session);
                }
                if id=="compact" {
                    if session.private_context()||menu.is_none()||media.needs_foreground()||inbox.busy()||peer.deadline().is_some()||
                        keys.deadline().is_some()||players.deadline().is_some()||pointer.deadline().is_some()||cable.deadline().is_some()||actions.deadline().is_some(){
                        panel.take();
                        display(&mut view,&mut generation);
                        tell(&view,json!({"type":"error","message":"请先解锁，退出隐私模式并结束正在进行的操作"}));
                        return;
                    }
                    if let Some(p)=&panel{p.show();return;}
                    match Panel::open(target,session.preferences.scale,true){
                        Ok(mut p)=>{
                            if let Some((seconds,epoch))=wait_offer&&
                                (epoch!=service_gate.epoch()||media.standby_check(session,seconds).is_err()||p.offer(seconds,epoch).is_err()){
                                tell(&view,json!({"type":"error","message":"无法准备等待，请重新核对"}));
                                return;
                            }
                            keys.forget_context();
                            inbox.invalidate();media.close_group();session.end_view();
                            actions.stop(true);peer.stop(true);
                            let _=session.call(json!({"type":"speech_stop"}));
                            panel=Some(p);
                            view.take();
                        },
                        Err(reason)=>{
                            display(&mut view,&mut generation);
                            tell(&view,json!({"type":"error","message":reason}));
                        }
                    }
                    return;
                }
                if matches!(id.as_str(),"lock"|"quit"|"emergency"){panel.take();}
                if let Some(report)=cable.stop(session,"已停止声音转接"){tell(&view,report);}
                if let Some(report)=pointer.stop(session,"菜单操作，已停止指针控制"){tell(&view,report);}
                if let Some(report)=players.stop(session,"已停止控制"){tell(&view,report);}
                if let Some(report)=actions.stop(true){tell(&view,report);}
                if let Some(report)=keys.stop(session,"菜单操作，已停止观察"){tell(&view,report);}
                inbox.invalidate();
                peer.stop(true);
                tell(&view, peer.state());
                if id == "quit" {
                    *flow = ControlFlow::Exit;
                    return;
                }
                if id=="unlock"{
                    if session.locked {
                        if session.tray_unlock().is_ok(){
                            tell(&view,json!({"type":"refresh","message":"已从托盘解除口袋锁"}));
                        }else{
                            tell(&view,json!({"type":"error","message":"本机数据无法核对，轻遥保持锁定"}));
                        }
                    }
                    return;
                }
                if matches!(id.as_str(), "emergency" | "lock") {
                    keys.forget_context();tell(&view,keys.profile());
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
                    if let Some(v)=view.as_ref(){
                        if let Some(mut p)=panel.take()&&handoff&&!p.transfer(&v.window,&media){
                            p.cancel(&mut media,session);
                        }
                    }
                    else if let Some(p)=panel.as_mut(){p.warn();}
                    else if let Some(icon)=menu.as_ref(){let _=icon.set_tooltip(Some("轻遥 · 主窗口打开失败，请检查系统网页组件"));}
                    if existing {tell(&view,json!({"type":"page","page":opening}));}
                }
            }
            Event::UserEvent(Message::Browser(epoch, msg, pending,entered,service_epoch))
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
                        if let Some(t)=trial.as_mut(){
                            if t.sample("open").is_err(){*flow=ControlFlow::ExitWithCode(1);return;}
                            media.stop(session,true);session.end_view();view.take();inbox.invalidate();
                            if t.close(Instant::now()).is_err(){*flow=ControlFlow::ExitWithCode(1);return;}
                            if let Some(tick)=t.next(){*flow=ControlFlow::WaitUntil(tick);}
                            return;
                        }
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
                let cmd=request["type"].as_str().unwrap_or("");
                let cancelled=entered!=barrier.current();
                if cmd=="snapshot"&&!testing&&!session.monitored{
                    session.monitored=crate::session::native(json!({"type":"watchPower","on":true})).is_ok_and(|r|r["ok"]==true);
                    if session.monitored&&let Some(icon)=menu.as_ref(){let _=icon.set_tooltip(Some("轻遥 · 本机"));}
                }
                if !cmd.starts_with("routine_")&&!matches!(cmd,"snapshot"|"device"|"key_profile"|"shortcut_state"|"voice_state"|"practice_summary")
                    && let Some(report)=actions.stop(true){tell(&view,report);}
                if !cmd.starts_with("player_")&&!matches!(cmd,"snapshot"|"device"|"key_profile"|"shortcut_state") &&
                    let Some(report)=players.stop(session,"已停止控制，请重新选择播放器"){tell(&view,report);}
                if !cmd.starts_with("pointer_")&&!matches!(cmd,"snapshot"|"device"|"key_profile"|"shortcut_state") &&
                    let Some(report)=pointer.stop(session,"指针控制已结束"){tell(&view,report);}
                if !cmd.starts_with("cable_")&&!matches!(cmd,"snapshot"|"device"|"key_profile"|"shortcut_state") &&
                    let Some(report)=cable.stop(session,"当前操作已变化，停止转接"){tell(&view,report);}
                let result = (|| {
                    if matches!(cmd,"compact_open"|"standby_open"){
                        let seconds=if cmd=="standby_open"{
                            let n=request["seconds"].as_u64().ok_or("请选择等待时长")?;
                            media.standby_check(session,n)?;
                            n
                        }else{0};
                        if testing||request["confirmed"]!=true||menu.is_none()||session.private_context()
                            ||session.revision!=request["revision"]||service_epoch!=service_gate.epoch()||
                            session.call(json!({"type":"foreground"}))?["active"]!=true{
                            return Err("请先解锁并回到轻遥前台");
                        }
                        proxy.send_event(Message::Compact(epoch,service_epoch,seconds)).map_err(|_|"无法打开轻面板")?;
                        return Ok(Value::Null);
                    }
                    media.entered=service_epoch;
                    if service_epoch!=service_gate.epoch() && matches!(cmd,"voice_start"|"voice_retake"|"voice_retry"|"rewrite"|"service_probe"|"vault_save"|"vault_remove"){return Err("本次请求已取消");}
                    if cmd=="service_probe" && (before||keys.deadline().is_some()||inbox.busy()){return Err("请先关闭双机连接或等待当前操作结束");}
                    if matches!(cmd,"cable_start"|"cable_list"|"cable_plan"|"cable_network"|"cable_link") && cancelled{return Err("转接已取消");}
                    if let Some(value)=cable.handle(session,&request,before||media.needs_foreground()||keys.deadline().is_some()||inbox.busy())?{
                        if matches!(cmd,"cable_start"|"cable_link"){media.close_group();}
                        return Ok(value);
                    }
                    if let Some(value)=pointer.handle(session,&request,before||media.needs_foreground()||keys.deadline().is_some()||inbox.busy())?{return Ok(value);}
                    if let Some(value)=players.handle(session,&request,before||media.needs_foreground()||keys.deadline().is_some()||inbox.busy())?{return Ok(value);}
                    if matches!(cmd,"routine_start"|"routine_preview") && entered!=barrier.current(){return Err("操作已被取消");}
                    if let Some(value)=actions.handle(session,&request,before||media.needs_foreground()||keys.deadline().is_some()||inbox.busy())?{
                        if cmd=="routine_start"{media.close_group();}
                        return Ok(value);
                    }
                    if request["type"]=="practice_start"&&view.as_ref().is_some_and(|v|
                        request["run"].as_u64().unwrap_or(0)<=v.closed.load(std::sync::atomic::Ordering::Acquire)){
                        return Err("练习已关闭");
                    }
                    if request["type"]=="practice_start" && before{return Err("请先停止双机连接，再核对按键");}
                    if let Some(value)=keys.handle(session,&request,media.capturing())?{return Ok(value);}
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
                    if let Some(report)=cable.native(session,&msg){tell(&view,report);}
                    if let Some(report)=pointer.native(session,&msg){tell(&view,report);}
                    if let Some(report)=players.native(session,&msg){tell(&view,report);}
                    if let Some(report)=actions.native(session,&msg){tell(&view,report);}
                    if msg["type"]=="error"&&!session.private_context(){tell(&view,json!({"type":"error","message":"系统未能完成所选动作，请核对状态"}));}
                    if let Some(report)=keys.native(session,&msg){
                        tell(&view,report);
                    }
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
            Event::MainEventsCleared=>{if let Some(report)=actions.tick(session){tell(&view,report);}}
            _ => {}
        }
        if let Some(p)=panel.as_mut()&&p.check(&media).is_err(){
            p.cancel(&mut media,session);
            panel.take();
        }
        if let Some(report)=cable.tick(session){tell(&view,report);}
        if let Some(report)=pointer.expire(session){tell(&view,report);}
        if let Some(report)=players.expire(session){tell(&view,report);}
        if keys.deadline().is_some_and(|t|t<=Instant::now()) &&
           let Some(report)=keys.stop(session,"一分钟已到，观察已停止"){tell(&view,report);}
        if peer.expire() {
            tell(&view, peer.state());
        }
        if !testing
            && !matches!(flow, ControlFlow::ExitWithCode(_))
            && let Some(until) = peer.deadline().into_iter().chain(media.deadline()).chain(keys.deadline()).chain(actions.deadline()).chain(players.deadline()).chain(pointer.deadline()).chain(cable.deadline()).min()
        {
            *flow = ControlFlow::WaitUntil(until);
        }
    })
}
