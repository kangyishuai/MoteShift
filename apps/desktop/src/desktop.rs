mod timing;
use timing::{Phase, Timeout, Trace};

use crate::idle::workspace;
use crate::windows::Owned;
use crate::{
    compact::{Outcome, Panel},
    media::{Media, Reply},
    resident,
    session::Session,
};
use moteshift::storage::{Result, Store};
use moteshift_core::residency::{Grace, Mode};
use resident::Supervisor;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::window::WindowBuilder;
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
    include_str!("../ui/handset.js"),
    "\n",
    include_str!("../ui/review.js"),
    "\n",
    include_str!("../ui/dictionary.js"),
    "\n",
    include_str!("../ui/workflows.js"),
    "\n",
    include_str!("../ui/selection.js"),
    include_str!("../ui/draft.js"),
    "\n",
    include_str!("../ui/preferences.js"),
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
    include_str!("../ui/presets.js"),
    "\n",
    include_str!("../ui/key-changes.js"),
    "\n",
    include_str!("../ui/layers.js"),
    "\n",
    include_str!("../ui/keys.js"),
    "\n",
    include_str!("../ui/rehearsal.js"),
    "\n",
    include_str!("../ui/battery.js"),
    "\n",
    include_str!("../ui/soundcheck.js"),
    "\n",
    include_str!("../ui/inventory.js"),
    "\n",
    include_str!("../ui/command.js"),
    "\n",
    include_str!("../ui/cleanup.js"),
    "\n",
    include_str!("../ui/segments.js"),
    "\n",
    include_str!("../ui/recovery.js"),
    "\n",
    include_str!("../ui/services.js"),
    "\n",
    include_str!("../ui/editor.js"),
    "\n",
    include_str!("../ui/destination.js"),
    "\n",
    include_str!("../ui/ime.js"),
    "\n",
    include_str!("../ui/narration.js"),
    "\n",
    include_str!("../ui/computer.js"),
    "\n",
    include_str!("../ui/realtime.js"),
    "\n",
    include_str!("../ui/hotwords.js"),
    "\n",
    include_str!("../ui/reading.js"),
    "\n",
    include_str!("../ui/launch.js"),
    "\n",
    include_str!("../ui/media.js"),
    "\n",
    include_str!("../ui/task-link.js"),
    "\n",
    include_str!("../ui/outgoing.js"),
    "\n",
    include_str!("../ui/letter.js"),
    "\n",
    include_str!("../ui/connection.js"),
    "\n",
    include_str!("../ui/peer.js"),
    "\n",
    include_str!("../ui/task-window.js"),
    "\n",
    include_str!("../ui/locate.js"),
    "\n",
    include_str!("../ui/dsh.js"),
    "\n",
    include_str!("../ui/claude.js"),
    "\n",
    include_str!("../ui/board.js"),
    "\n",
    include_str!("../ui/permissions.js"),
    "\n",
    include_str!("../ui/tasks.js"),
    "\n",
    include_str!("../ui/diagnostics.js"),
    "\n",
    include_str!("../ui/equipment.js"),
    "\n",
    include_str!("../ui/guide.js"),
    "\n",
    include_str!("../ui/forms.js"),
    "\n",
    include_str!("../ui/models.js"),
    "\n",
    include_str!("../ui/switcher.js"),
    "\n",
    include_str!("../ui/prompts.js"),
    "\n",
    include_str!("../ui/history.js"),
    "\n",
    include_str!("../ui/backup.js"),
    "\n",
    include_str!("../ui/updates.js"),
    "\n",
    include_str!("../ui/app.js")
);

#[derive(Clone)]
struct Interrupts {
    barrier: crate::actions::Signal,
    audio_guard: crate::cable::Feed,
    service_gate: crate::media::Gate,
    peer_stop: crate::peer::Interlock,
    status_stop: moteshift::activity::Shutoff,
    assistant_stop: crate::inbox::Abort,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LocalSettings {
    Example,
    DictionaryReview,
    DictionarySave,
    Workflow,
    Remember,
    Restore,
    Equipment,
    Hotwords,
    VoiceOffer,
    Prompt,
    PromptWrite,
    History,
    BackupRead,
    BackupWrite,
}
impl LocalSettings {
    fn parse(cmd: &str, request: &Value) -> Option<Self> {
        match cmd {
            "workflow_preview" | "dictionary_sample" => Some(Self::Example),
            "dictionary_review" => Some(Self::DictionaryReview),
            "dictionary_save" => Some(Self::DictionarySave),
            "workflow_default" => Some(Self::Workflow),
            "hotwords_preview" => Some(Self::Hotwords),
            "voice_offer" => Some(Self::VoiceOffer),
            "history_open"
            | "history_search"
            | "history_save_review"
            | "history_detail"
            | "history_review"
            | "history_apply" => Some(Self::History),
            "restore_choose" | "restore_preview" | "restore_page" | "restore_review"
            | "backup_export" => Some(Self::BackupRead),
            "restore_apply" => Some(Self::BackupWrite),
            "prompt_sample" | "prompt_preview" | "prompt_apply" => Some(Self::Prompt),
            "prompt_save" => Some(Self::PromptWrite),
            "recognizer_point" if request["operation"] == "restore" => Some(Self::Restore),
            "recognizer_point" => Some(Self::Remember),
            "equipment_prepare" | "equipment_check" => Some(Self::Equipment),
            _ => None,
        }
    }
    fn changes_defaults(self) -> bool {
        matches!(
            self,
            Self::Workflow
                | Self::Restore
                | Self::DictionarySave
                | Self::BackupWrite
                | Self::PromptWrite
        )
    }
    fn admit(
        self,
        stale: bool,
        busy: bool,
        watching: bool,
    ) -> std::result::Result<(), &'static str> {
        if stale {
            return Err("本次选择已取消");
        }
        if !matches!(self, Self::Example | Self::DictionaryReview)
            && (busy || self.changes_defaults() && watching)
        {
            return Err("请先结束当前操作、状态接收或双机连接，再继续");
        }
        Ok(())
    }
}

enum Message {
    Menu(String),
    Supervisor(Supervisor),
    FinishClose(u64),
    Compact(u64, u64, u64),
    Key(crate::keys::KeyEvent),
    Browser(
        u64,
        String,
        Arc<std::sync::atomic::AtomicUsize>,
        u64,
        u64,
        u64,
        u64,
    ),
    Native(String, Instant),
    Inventory,
    Media(Reply),
    Generated(crate::media::Generated),
    Realtime(crate::media::StreamEvent),
    Editor(crate::media::EditorEvent),
    Checked(crate::media::Checked),
    Equipment(crate::media::AudioReport),
    Inbox(crate::inbox::Completion),
    Peer(Box<crate::peer::Envelope>),
}

// A WebView owns exactly one workspace document and one generation of
// IPC replies. Its navigation handler must not replace the active page.
// The skip link moves focus in the existing DOM, without a fragment URL.
#[cfg(windows)]
const WORKSPACE_DOCUMENTS: &[&str] = &["https://moteshift.localhost/index.html"];
#[cfg(target_os = "macos")]
const WORKSPACE_DOCUMENTS: &[&str] = &["about:blank", "about:srcdoc"];

#[derive(Default)]
struct WorkspaceDocument {
    opened: std::cell::Cell<Option<&'static str>>,
    probing: std::cell::Cell<bool>,
    rejected_reload: std::cell::Cell<bool>,
}

impl WorkspaceDocument {
    fn allow(&self, url: &str) -> bool {
        let Some(current) = WORKSPACE_DOCUMENTS.iter().copied().find(|v| *v == url) else {
            return false;
        };
        let Some(opened) = self.opened.get() else {
            self.opened.set(Some(current));
            return true;
        };
        if self.probing.get() && opened == current {
            self.rejected_reload.set(true);
        }
        false
    }

    fn begin_probe(&self) -> bool {
        self.opened.get().is_some() && !self.probing.replace(true)
    }
}

struct View {
    web: WebView,
    document: std::rc::Rc<WorkspaceDocument>,
    #[cfg(windows)]
    _context: wry::WebContext,
    window: Owned,
    generation: u64,
    draft_ingress: Arc<crate::media::DraftIngress>,
    observations: Arc<crate::keys::ObservationGate>,
    pending: Arc<std::sync::atomic::AtomicUsize>,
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

#[cfg(windows)]
fn browser_directory(workspace: &std::path::Path) -> Result<PathBuf> {
    use std::os::windows::fs::MetadataExt;
    let path = workspace.join("WebView2");
    let bad = "无法打开本机网页组件目录";
    if !workspace.is_absolute() || workspace.is_symlink() {
        return Err(bad);
    }
    if let Err(e) = std::fs::create_dir(&path)
        && e.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(bad);
    }
    let metadata = path.symlink_metadata().map_err(|_| bad)?;
    const REPARSE_POINT: u32 = 0x400;
    if !metadata.is_dir() || metadata.file_attributes() & REPARSE_POINT != 0 {
        return Err(bad);
    }
    Ok(path)
}

// Assemble directly into the one owned document that the WebView needs.
// Do not make a second owned copy of the script or an intermediate page.
fn content_from(template: &str, testing: bool) -> Result<String> {
    let (head, body) = template
        .split_once("/*MOTE_STYLE*/")
        .ok_or("页面样式缺失")?;
    let (middle, tail) = body.split_once("/*MOTE_APP*/").ok_or("页面代码缺失")?;
    let self_test = if testing {
        concat!("\n", include_str!("../ui/selftest.js"))
    } else {
        ""
    };
    Ok([head, CSS, middle, SCRIPT, self_test, tail].concat())
}

fn open_view(
    target: &EventLoopWindowTarget<Message>,
    proxy: Arc<EventLoopProxy<Message>>,
    generation: u64,
    testing: bool,
    interrupts: Interrupts,
    _workspace: &std::path::Path,
    trace: &Trace,
) -> Result<View> {
    let Interrupts {
        barrier,
        audio_guard,
        service_gate,
        peer_stop,
        status_stop,
        assistant_stop,
    } = interrupts;
    let mut builder = WindowBuilder::new()
        .with_title("轻遥  ·  MoteShift")
        .with_inner_size(LogicalSize::new(1110., 760.))
        .with_min_inner_size(LogicalSize::new(570., 520.))
        .with_visible(false);
    if testing {
        builder = builder.with_focused(false);
    }
    trace.note(Phase::WindowBegin);
    let native = builder.build(target).map_err(|_| "无法启动窗口")?;
    trace.note(Phase::WindowCreated);
    let window = Owned::new(native)?;
    if testing {
        window.verify()?;
        trace.note(Phase::WindowVerified);
    }
    if let Some(monitor) = window.current_monitor() {
        let p = monitor.position();
        let m = monitor.size();
        let w = window.outer_size();
        window.set_outer_position(tao::dpi::PhysicalPosition::new(
            p.x + (m.width.saturating_sub(w.width) / 2) as i32,
            p.y + (m.height.saturating_sub(w.height) / 2) as i32,
        ));
    }
    let content = content_from(HTML, testing)?;
    let observations = Arc::new(crate::keys::ObservationGate::default());
    let stop_run = observations.clone();
    let draft_ingress = Arc::new(crate::media::DraftIngress::default());
    let edits = Arc::downgrade(&draft_ingress);
    let pending = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let queue = pending.clone();
    let document = std::rc::Rc::new(WorkspaceDocument::default());
    #[cfg(target_os = "macos")]
    let builder = {
        let allowed = document.clone();
        WebViewBuilder::new()
            .with_html(content)
            .with_navigation_handler(move |url| allowed.allow(&url))
    };
    // Even a private controller can create a WebView2 runtime folder next
    // to the executable. Keep it in this user's (or this test's) workspace.
    #[cfg(windows)]
    let mut context = {
        trace.note(Phase::ContextBegin);
        let context = wry::WebContext::new(Some(browser_directory(_workspace)?));
        trace.note(Phase::ContextReady);
        context
    };
    #[cfg(windows)]
    let builder = {
        use std::borrow::Cow;
        use wry::WebViewBuilderExtWindows;
        let protocol = trace.clone();
        let navigation = trace.clone();
        let allowed = document.clone();
        // Give WebView2 a concrete document URL. Wry intercepts this private
        // scheme in-process. There is no filesystem root or HTTP listener.
        WebViewBuilder::new_with_web_context(&mut context)
            .with_https_scheme(true)
            .with_custom_protocol("moteshift".into(), move |_, request| {
                protocol.note(Phase::Document);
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
                navigation.note(Phase::Navigation);
                let ok = allowed.allow(&url);
                if testing {
                    eprintln!("WebView2 navigation accepted={ok}");
                }
                ok
            })
    };
    let load = trace.clone();
    let inbound = trace.clone();
    let builder = builder
        .with_incognito(true)
        .with_devtools(false)
        .with_on_page_load_handler(move |phase, _| {
            if testing {
                let finished = matches!(phase, wry::PageLoadEvent::Finished);
                load.note(if finished {
                    Phase::LoadFinished
                } else {
                    Phase::LoadStarted
                });
                eprintln!("Desktop view load finished={finished}");
            }
        })
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_permission_handler(|_| wry::PermissionResponse::Deny)
        .with_ipc_handler(move |request| {
            inbound.note(Phase::IpcReceived);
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
            // A retired page must not revoke a task in a later workspace.
            let Some(ingress) = edits.upgrade() else {
                return;
            };
            use std::sync::atomic::Ordering::Relaxed;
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
            let mut refusal = None;
            if request.body().len() <= 524288
                && let Ok(r) = serde_json::from_str::<Value>(request.body())
            {
                if r["type"] == "draft_guard" {
                    if ingress.mark(&r) {
                        peer_stop.editor_changed();
                    }
                    return;
                }
                if ingress.allows(&r) {
                    assistant_stop.incoming(&r);
                    status_stop.incoming(&r);
                    service_gate.incoming(&r);
                    peer_stop.incoming(&r);
                } else {
                    refusal = Some(json!({"type":"draft_declined","seq":r["seq"]}).to_string());
                }
            }
            let service_epoch = service_gate.epoch();
            let speech_epoch = service_gate.speech_epoch();
            let entered = barrier.current();
            let n = pending.load(Relaxed);
            let stop = request.body().len() <= 1024
                && serde_json::from_str::<Value>(request.body())
                    .is_ok_and(|r| stop_run.incoming(&r, n < 64 && refusal.is_none()));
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
                                | "tts_unlist"
                                | "tts_drop"
                                | "live_drop"
                                | "editor_drop"
                                | "hotwords_drop"
                                | "voice_offer_drop"
                                | "dictionary_drop"
                                | "restore_drop"
                                | "prompt_drop"
                                | "history_drop"
                                | "segments_drop"
                                | "switch_drop"
                                | "equipment_drop"
                                | "battery_drop"
                                | "soundcheck_drop"
                                | "voice_unlist"
                                | "ime_drop"
                                | "diagnostic_drop"
                                | "update_drop"
                                | "destination_cancel"
                                | "voice_discard"
                                | "speech_stop"
                                | "service_stop"
                                | "cable_stop"
                                | "pointer_stop"
                                | "player_stop"
                                | "routine_stop"
                                | "practice_stop"
                                | "peer_stop_letter"
                                | "peer_decline"
                                | "peer_letter_drop"
                                | "peer_stop"
                                | "task_abort"
                                | "task_command_drop"
                                | "task_window_drop"
                                | "task_open_drop"
                                | "task_watch_cancel"
                                | "task_watch_stop"
                                | "task_watch_end"
                                | "vault_remove"
                        )
                    )
                });
            if request.body().len() <= 524288 && (stop || n < 64 || urgent && n < 72) {
                pending.fetch_add(1, Relaxed);
                if proxy
                    .send_event(Message::Browser(
                        generation,
                        refusal.unwrap_or_else(|| request.into_body()),
                        pending.clone(),
                        entered,
                        service_epoch,
                        speech_epoch,
                        peer_stop.epoch(),
                    ))
                    .is_err()
                {
                    pending.fetch_sub(1, Relaxed);
                }
            }
        });
    trace.note(Phase::BrowserBegin);
    let web = builder
        .build(&*window)
        .map_err(|_| "无法加载系统网页组件，请检查 WebView2 或 WebKit")?;
    trace.note(Phase::BrowserCreated);
    if !testing {
        window.set_visible(true);
        window.set_focus();
    }
    Ok(View {
        web,
        document,
        #[cfg(windows)]
        _context: context,
        window,
        generation,
        draft_ingress,
        observations,
        pending: queue,
    })
}

fn tray(proxy: Arc<EventLoopProxy<Message>>, interrupts: Interrupts) -> Result<TrayIcon> {
    let Interrupts {
        barrier,
        audio_guard,
        service_gate,
        peer_stop,
        status_stop,
        assistant_stop,
    } = interrupts;
    install_menu(move |id| {
        peer_stop.revoke();
        barrier.cancel();
        audio_guard.revoke();
        if matches!(id.as_str(), "emergency" | "lock" | "quit") {
            assistant_stop.stop();
            status_stop.revoke();
            service_gate.revoke();
        }
        let _ = proxy.send_event(Message::Menu(id));
    })
}
pub(super) fn install_menu(listener: impl Fn(String) + Send + Sync + 'static) -> Result<TrayIcon> {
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
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| listener(event.id.0))));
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

fn hold_temporary_input(view: &Option<View>, session: &Session) -> bool {
    if !session.private_context()
        && view
            .as_ref()
            .is_some_and(|v| v.draft_ingress.pending(session.view))
    {
        tell(
            view,
            json!({"type":"error","message":"有临时输入尚未处理。请回到语音草稿核对两版后再关窗。"}),
        );
        return true;
    }
    false
}

fn tell(view: &Option<View>, event: Value) {
    queue_reply(view, event);
}

// Queue acceptance is not proof that the page consumed a reply.
fn queue_reply(view: &Option<View>, event: Value) -> bool {
    if let Some(v) = view {
        v.draft_ingress.published(&event);
        // Evaluate data as JSON. A JavaScript object literal has special
        // semantics for keys like "__proto__", even when the key is quoted.
        let data = json!(event.to_string());
        return v
            .web
            .evaluate_script(&format!("window.moteReceive?.(JSON.parse({data}))"))
            .is_ok();
    }
    false
}

fn sound_compatible(cmd: &str) -> bool {
    matches!(
        cmd,
        "voice_state"
            | "snapshot"
            | "device"
            | "key_profile"
            | "shortcut_state"
            | "peer_state"
            | "task_list"
            | "task_hints"
            | "mounted"
            | "practice_forget"
            | "practice_summary"
            | "lock"
            | "private"
            | "private_clear"
            | "emergency"
            | "desktop_quit"
            | "voice_cancel"
            | "voice_discard"
            | "voice_unlist"
            | "speech_stop"
            | "service_stop"
            | "cable_stop"
            | "pointer_stop"
            | "player_stop"
            | "routine_stop"
            | "practice_stop"
            | "task_abort"
            | "task_watch_cancel"
            | "task_watch_stop"
            | "task_watch_end"
            | "peer_stop"
            | "destination_cancel"
            | "peer_cancel_review"
            | "tts_unlist"
            | "close_hint"
    ) || cmd.ends_with("_drop")
}

fn verify_bridge() -> Result<()> {
    // Preview the fixed recovery text without presenting a system dialog.
    for (issue, hints) in [
        (
            "occupied",
            ["已有窗口", "打开轻遥", "设置 → 通用 → 退出轻遥"],
        ),
        ("unavailable", ["保留原文件", "读写权限", "不要删除"]),
        ("single", ["单进程", "手动锁定", "偏好不会改变"]),
    ] {
        let preview = if issue == "single" {
            resident::single_prompt(true)?
        } else {
            crate::session::native(json!({"type":"startupNoticePreview","issue":issue}))?
        };
        if !preview["message"]
            .as_str()
            .is_some_and(|text| hints.iter().all(|hint| text.contains(hint)))
        {
            return Err("启动问题的提示不完整");
        }
    }
    for issue in ["unknown", "single"] {
        if crate::session::native(json!({"type":"startupNoticePreview","issue":issue})).is_ok() {
            return Err("未确认的启动提示未被拒绝");
        }
    }
    // This process has never started an observation. A clean, idempotent
    // release must never substitute for an actual reviewed result.
    for cleanup in [
        json!({"type":"practiceStop"}),
        json!({"type":"practiceStop","epoch":"0000000000000051"}),
    ] {
        let absent = crate::session::native(cleanup)?;
        if absent["ok"] != true || absent["reviewable"] != false {
            return Err("未开始的验键不应产生可复查结果");
        }
    }
    #[cfg(windows)]
    if crate::session::native(json!({"type":"linkEntryTest"}))?["ok"] != true {
        return Err("现场核对输入自测未通过");
    }
    if !crate::session::native(json!({"type":"ordinaryCheckHost"}))?["ordinary"].is_boolean() {
        return Err("普通权限检查未返回明确结果");
    }
    if crate::session::native(json!({"type":"practiceIdentityTest"}))?["ok"] != true {
        return Err("验键身份自测未通过");
    }
    let probe = crate::session::native(json!({"type":"soundcheckTest"}))?;
    if !crate::media::packet_probe(&probe) {
        return Err("遥控器试音计量或听写收包计时检查未通过");
    }
    if crate::session::native(json!({"type":"batteryTest"}))?["ok"] != true {
        return Err("电量与设备标识解码自测未通过");
    }
    if crate::session::native(json!({"type":"switchPrivacyTest"}))?["ok"] != true {
        return Err("窗口隐私清单自测未通过");
    }
    let sample = moteshift_platform::backup_document(Some(moteshift::storage::local_ref()?))?;
    let envelope: Value = serde_json::from_str(&sample).map_err(|_| "备份容量自测响应不完整")?;
    let text = envelope["text"].as_str().ok_or("未读到合成备份")?;
    let local = moteshift::config::Preferences::default();
    if text.len() != moteshift::config::MAX_CONFIG || local.restore(text)? != local {
        return Err("备份转义容量自测失败");
    }
    for grants in 0..=3 {
        let steps = std::cell::Cell::new(0);
        let sample =
            moteshift_platform::guarded_switch(r#"{"type":"switchGuardTest"}"#, move || {
                steps.set(steps.get() + 1);
                steps.get() <= grants
            })?;
        let reply: Value = serde_json::from_str(&sample).map_err(|_| "切窗步骤回执异常")?;
        if reply["mask"] != (1_u64 << grants) - 1 {
            return Err("切窗撤销自测未通过");
        }
    }
    let probe = json!({"type":"guardTest"});
    for granted in [true, false] {
        let raw = moteshift_platform::guarded(&probe.to_string(), move || granted)?;
        let value: Value = serde_json::from_str(&raw).map_err(|_| "原生许可回执无效")?;
        if value["accepted"] != granted || value["again"] != false {
            return Err("原生一次许可未隔离");
        }
    }
    for name in ["report", "backup"] {
        for accepted in 0..=2 {
            let sample = json!({"type":"reportTest","name":name,"serial":moteshift::storage::local_ref()?.to_string()});
            let checkpoints = std::rc::Rc::new(std::cell::Cell::new(0));
            let seen = checkpoints.clone();
            let raw = moteshift_platform::guarded_export(&sample.to_string(), move || {
                seen.set(seen.get() + 1);
                seen.get() <= accepted
            })?;
            let result: Value = serde_json::from_str(&raw).map_err(|_| "临时文件自测响应异常")?;
            if result["saved"] != (accepted == 2)
                || result["verified"] != true
                || checkpoints.get() != (accepted + 1).min(2)
            {
                return Err("临时摘要或备份写入、取消未通过");
            }
        }
    }
    if crate::session::native(probe)?["accepted"] != false {
        return Err("原生操作缺少许可");
    }
    let reply = crate::session::native(json!({"type":"ping"}))?;
    if reply["ok"] != true {
        return Err("原生通信自测失败");
    }
    #[cfg(target_os = "macos")]
    {
        let flags = &reply["example"];
        if reply["yes"] != true
            || reply["no"] != false
            || flags["count"].as_u64() != Some(1)
            || flags["matched"] != true
            || flags["read"] != false
            || flags["accessibility"] != true
            || flags["bluetooth"] != false
            || flags["microphone"] != true
            || flags["isolation"] != false
        {
            return Err("原生开关值与计数不能互换");
        }
    }
    Ok(())
}

/// A command hook never opens a workspace. Silent success avoids influencing
/// a host decision. Bound even a pipe whose writer never closes its end.
fn status_hook() {
    use std::io::IsTerminal;
    use std::sync::mpsc;
    let mut args = std::env::args_os().skip(2);
    let Some(provider) = args.next().and_then(|v| v.into_string().ok()) else {
        return;
    };
    if args.next().is_some()
        || std::io::stdin().is_terminal()
        || !matches!(
            provider.as_str(),
            "codex" | "claude" | "dsh" | "opencode" | "antigravity"
        )
    {
        return;
    }
    let Ok(dir) = data_path(false) else {
        return;
    };
    let (done, notify) = mpsc::sync_channel(1);
    let Ok(worker) = std::thread::Builder::new()
        .name("activity-hook".into())
        .spawn(move || {
            let _ = moteshift::activity::ingest(&dir, &provider, std::io::stdin().lock());
            let _ = done.send(());
        })
    else {
        return;
    };
    if notify.recv_timeout(Duration::from_secs(2)).is_ok() {
        let _ = worker.join();
    }
}

// A worker exiting for a different view generation (or before its hidden
// self-test reports success) is not evidence of a completed measurement.
fn worker_completed(generation: u64, ready: Option<u64>, inspect: bool, verified: u8) -> bool {
    generation != 0 && ready == Some(generation) && (!inspect || verified == 2)
}

pub fn launch() -> Result<()> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--status-hook")) {
        status_hook();
        std::process::exit(0);
    }
    let mode = std::env::args().nth(1);
    if mode.as_deref() == Some("--native-test") {
        if let Some(expected) = std::env::args().nth(2)
            && let Err(reason) = crate::build_info::check(&expected)
        {
            // Deliberately distinct from launch failures. Packaging tests
            // an incorrect identity first to reject older, unaware hosts.
            eprintln!("MoteShift: {reason}");
            std::process::exit(65);
        }
        moteshift_platform::listen(|_| {});
        verify_bridge()?;
        println!(
            "Native platform: JSON round trip, bounded import, report and backup allow/cancel, no device operation"
        );
        return Ok(());
    }
    let mut trial = if mode.as_deref() == Some("--single-cycle-test") {
        Some(crate::idle::Trial::new(std::env::args().skip(2))?)
    } else {
        None
    };
    if matches!(
        mode.as_deref(),
        Some("--resident-test" | "--split-cycle-test" | "--cycle-test")
    ) {
        let profile = if mode.as_deref() == Some("--cycle-test") {
            Mode::Regular
        } else {
            Mode::Light
        };
        return resident::run(None, mode.as_deref(), profile);
    }
    let warm_probe = mode.as_deref() == Some("--regular-window-test");
    let worker_test = mode.as_deref() == Some("--window-test") || warm_probe;
    let testing = mode.as_deref() == Some("--self-test") || trial.is_some() || worker_test;
    let worker = matches!(mode.as_deref(), Some("--window" | "--regular-window")) || worker_test;
    let profile = match mode.as_deref() {
        Some("--window" | "--window-test") => Mode::Light,
        Some("--regular-window" | "--regular-window-test") => Mode::Regular,
        _ => Mode::Single,
    };
    let mut grace = Grace::default();
    if worker && !moteshift_platform::window_owner() {
        return Err("工作区只能从本机的轻遥菜单启动");
    }
    let mut pause_count = 0_u8;
    let mut admitted = !worker;
    let mut managed = worker;
    let mut closing = None;
    let dir = data_path(testing)?;
    let (mut primary, workspace) = resident::initial_locks(
        &dir,
        !worker && !testing,
        mode.as_deref(),
        resident::startup_notice,
    )?;
    let light_pref = if testing {
        Some(false)
    } else {
        resident::enabled(&dir).ok()
    };
    if !testing && !worker && mode.as_deref() != Some("--single") {
        let requested = if matches!(mode.as_deref(), Some("--light" | "--light-tray"))
            || light_pref == Some(true)
        {
            Mode::Light
        } else {
            Mode::Regular
        };
        // Check for an orphaned session before starting the resident menu.
        drop(workspace);
        return resident::run(primary, mode.as_deref(), requested);
    }
    let mut guard = Some(workspace);
    let mut initial = Session::new(Store::open(&dir)?, testing)?;
    initial.residency = profile;
    initial.light_pref = light_pref;
    let device_signal = initial.inventory.changes.clone();
    let mut owned_session = Some(initial);
    let mut retire = false;
    // A synthetic worker exercises the production close path with pending IPC.
    let inspect_close = worker_test && std::env::args().nth(2).as_deref() == Some("--verify-close");
    let mut verified_closes = 0u8;
    let mut worker_ready = None;
    let mut retention = workspace::Retention::default();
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
    if let Some(s) = owned_session.as_ref() {
        media.sweep_history(s);
    }
    let service_gate = media.gate.clone();
    let realtime_input = media.stream_ingress();
    let mut peer = crate::peer::Peer::default();
    let mut inbox = crate::inbox::Inbox::default();
    let interrupts = Interrupts {
        status_stop: inbox.shutoff.clone(),
        assistant_stop: inbox.abort.clone(),
        barrier: barrier.clone(),
        audio_guard: audio_guard.clone(),
        service_gate: service_gate.clone(),
        peer_stop: peer.cancel.clone(),
    };
    let power_route = peer.cancel.clone();
    let stop_services = service_gate.clone();
    let stop_status = inbox.shutoff.clone();
    let stop_assistant = inbox.abort.clone();
    let stop_actions = barrier.clone();
    moteshift_platform::listen(move |event| {
        let received = Instant::now();
        if event.len() < 100
            && event.contains("inventoryChange")
            && let Ok(note) = serde_json::from_str::<Value>(&event)
            && note["type"] == "inventoryChange"
        {
            if note["lost"] == true {
                device_signal.lost();
            }
            let wake = device_signal.announce();
            power_route.revoke_roster();
            stop_services.remote_change();
            guard_input.revoke();
            stop_actions.cancel();
            if wake {
                let _ = native.send_event(Message::Inventory);
            }
            return;
        }
        if event.len() < 100
            && event.contains("powerPause")
            && serde_json::from_str::<Value>(&event).is_ok_and(|r| r["type"] == "powerPause")
        {
            device_signal.announce();
            stop_assistant.stop();
            stop_status.revoke();
            power_route.revoke();
            stop_services.revoke();
            stop_actions.cancel();
            guard_input.revoke();
            let _ = native.send_event(Message::Menu("lock".into()));
            return;
        }
        if realtime_input.route(&event, received) || guard_input.route(&event) {
            return;
        }
        let _ = native.send_event(Message::Native(event, received));
    });
    #[cfg(windows)]
    crate::raw_input::configure(&event_loop, testing)?;
    if testing {
        verify_bridge()?;
        if !crate::session::native(json!({"type":"foreground"}))?["active"].is_boolean() {
            return Err("原生焦点回执类型不正确");
        }
    }
    let mut menu: Option<TrayIcon> = None;
    let mut view: Option<View> = None;
    let mut generation = 0;
    let mut opening = if worker && !testing {
        std::env::args()
            .nth(2)
            .filter(|s| resident::page(s))
            .unwrap_or_else(|| "home".into())
    } else {
        "home".into()
    };
    let mut players = crate::players::Players::default();
    let mut pointer = crate::pointer::Pointer::default();
    let mut keys = crate::keys::Keys::default();
    if !testing {
        let keys_proxy = proxy.clone();
        let hot_stop = barrier.clone();
        let stop_feed = audio_guard.clone();
        let hot_route = peer.cancel.clone();
        let service_stop = service_gate.clone();
        let stop_status = inbox.shutoff.clone();
        let stop_assistant = inbox.abort.clone();
        keys.listen(move |e| {
            if e.is_emergency() {
                stop_assistant.stop();
                stop_status.revoke();
                hot_route.revoke();
                service_stop.revoke();
            }
            hot_stop.cancel();
            stop_feed.revoke();
            let _ = keys_proxy.send_event(Message::Key(e));
        });
    }
    let started = Instant::now();
    let trace = Trace::new(mode.as_deref(), started);
    let mut timeout = Timeout::default();
    let mut deadline = trial.as_ref().map_or_else(
        || started + Duration::from_secs(40),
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
            service_gate.revoke();
            actions.stop(true);
            inbox.end();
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
            primary.take();
            if testing {let _=std::fs::remove_dir_all(&dir);}
            if retire&&(!worker_test||worker_completed(generation,worker_ready,inspect_close,verified_closes)){
                if warm_probe&&workspace::send(workspace::LEAVING,generation).is_err(){std::process::exit(1);}
                if !testing&&resident::acknowledge_idle(pause_count).is_err(){std::process::exit(1);}
                std::process::exit(resident::IDLE);
            }
            if testing {std::process::exit(outcome);}
            return;
        }
        let Some(session) = owned_session.as_mut() else {
            return;
        };
        if let Event::WindowEvent{window_id,event:WindowEvent::Focused(false)|WindowEvent::CloseRequested,..}=&event
            && view.as_ref().is_some_and(|v|v.window.id()==*window_id){
            // Revoke before any cleanup which might have to wait on the OS.
            audio_guard.revoke();
            peer.cancel.revoke();
            service_gate.revoke();
            session.inventory.end();
            media.forget_prompt();
            media.forget_history();
            media.clear_switch();
            inbox.abort.stop();
            if media.speech_active(){
                let _=media.stop_reading(session);
                if !session.private_context(){tell(&view,media.state());}
            }
        }
        if let Event::WindowEvent{window_id,event:WindowEvent::Destroyed,..}=&event{
            let reused=view.as_ref().is_some_and(|v|v.window.id()==*window_id&&v.window.live())||
                panel.as_ref().is_some_and(|p|p.id()==*window_id&&p.live());
            if reused{
                if testing{eprintln!("Hidden view: retired ID reused, current view preserved");}
                return;
            }
            if view.as_ref().is_some_and(|v|v.window.id()==*window_id){audio_guard.revoke();peer.cancel.revoke();service_gate.revoke();inbox.abort.stop();let _=media.stop_reading(session);}
        }
        // Drain before handling any queued release, prompt or PCM result.
        // A same-model replacement is a new generation even if the count is one.
        if let Some(change)=session.inventory.pending(){
            audio_guard.revoke();
            media.clear_switch();
            session.cancel_unlock();
            if let Some(p)=panel.as_mut(){p.interrupt_press();}
            if let Some(report)=keys.stop(session,"设备已变化，请重新核对按键"){tell(&view,report);}
            if let Some(report)=actions.stop(false){tell(&view,report);}
            if let Some(report)=pointer.stop(session,"设备已变化，请重新选择控制目标"){tell(&view,report);}
            if let Some(report)=players.stop(session,"设备已变化，请在播放器核对上次操作"){tell(&view,report);}
            if let Some(report)=cable.stop(session,"设备已变化，请重新准备声音转接"){tell(&view,report);}
            let changed=media.remote_change(session);
            tell(&view,change);
            if changed&&!session.private_context(){tell(&view,media.state());}
        }
        keys.expire_counts(session);
        inbox.expire(session);
        let mut expired=||timeout.expired(Instant::now(), deadline, || {
            trace.note(Phase::TimedOut);
            eprintln!("Desktop view self-test timed out");
        });
        if testing && expired() {
            *flow = ControlFlow::ExitWithCode(1);
            return;
        }
        if let Some(v)=view.as_ref()
            && let Some(result)=keys.stop_requested(session,&v.observations){
            tell(&view,result);
        }
        let task_proxy = proxy.clone();
        let complete = move |result| {
            let _ = task_proxy.send_event(Message::Media(result));
        };
        if let Some(event)=media.expire_sound(session)&&!session.private_context(){tell(&view,event);}
        if let Some(event)=media.stream_pulse(session)&&!session.private_context(){tell(&view,event);}
        if media.keep_playing(session)&&!session.private_context(){tell(&view,media.state());}
        if let Some(event)=media.check_history(session){tell(&view,event);}
        if let Some(until) = media.deadline() {
            if Instant::now() >= until {
                media.expire(session);
                if !session.private_context(){tell(&view, media.state());}
            }
            if !testing && let Some(next) = media.deadline().into_iter().chain(media.playback_tick()).chain(media.stream_tick()).min() {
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
                *view = open_view(target, proxy.clone(), *generation, testing,interrupts.clone(),&dir,&trace)
                    .inspect_err(|_|trace.note(Phase::OpeningFailed)).ok();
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
        let event=match event{
            Event::UserEvent(Message::Supervisor(Supervisor::NextTestWindow)) if warm_probe && admitted=>{
                if grace.deadline().is_none_or(|due|Instant::now()>=due) || !retention.reuse(generation,Instant::now()) ||
                    view.is_some()||panel.is_some()||closing.is_some(){
                    *flow=ControlFlow::ExitWithCode(1);return;
                }
                grace.cancel();
                // A valid, completed close admits one more full self-test.
                // Never extend a deadline for callbacks of the same page.
                deadline=Instant::now()+Duration::from_secs(40);
                *flow=ControlFlow::WaitUntil(deadline);
                display(&mut view,&mut generation);
                if view.is_none(){*flow=ControlFlow::ExitWithCode(1);}
                return;
            }
            Event::UserEvent(Message::Supervisor(Supervisor::Grant)) if worker&&!admitted=>{
                if session.locked||service_gate.epoch()!=0{*flow=ControlFlow::ExitWithCode(1);return;}
                admitted=true;
                if opening=="compact"{
                    opening="home".into();
                    if menu.is_some()&&session.monitored&&!session.private_context()&&
                        let Ok(p)=Panel::open(target,session.preferences.scale,true){
                        panel=Some(p);return;
                    }
                }
                display(&mut view,&mut generation);
                if view.is_none(){*flow=ControlFlow::ExitWithCode(1);}
                return;
            }
            Event::UserEvent(Message::Supervisor(Supervisor::Pause)) if managed&&!testing&&admitted=>{
                // Only the normal, unlocked clean close can echo this count.
                // A newer queued lock cannot be consumed by an older exit.
                pause_count=pause_count.saturating_add(1);
                Event::UserEvent(Message::Menu("lock".into()))
            }
            Event::UserEvent(Message::Supervisor(Supervisor::Lost)) if worker=>{
                grace.cancel();
                if !admitted||testing{*flow=ControlFlow::ExitWithCode(1);return;}
                // If the coordinator exits unexpectedly keep drafts in the
                // existing worker, which already owns the tray and session lock.
                managed=false;
                session.residency=Mode::Single;
                primary=resident::guard(&dir,"resident.lock").ok();
                if primary.is_none()&&let Some(icon)=menu.as_ref(){
                    let _=icon.set_tooltip(Some("轻遥 · 请先保存草稿，再退出并重启"));
                }
                Event::UserEvent(Message::Menu("lock".into()))
            }
            Event::WindowEvent{window_id,event:WindowEvent::CloseRequested,..}
                if view.as_ref().is_some_and(|v|v.window.id()==window_id)=>{
                if (worker_test||trial.is_some()) && worker_ready!=Some(generation) {
                    *flow=ControlFlow::ExitWithCode(1);return;
                }
                if hold_temporary_input(&view,session){closing=None;return;}
                // Recheck a previous cancellation only on a real close of
                // this window, never on a queued FinishClose or a timeout.
                if managed&&closing!=Some(generation)&&let Some(report)=media.check_sound_before_close(session)&&!session.private_context(){
                    tell(&view,report);
                }
                inbox.end();
                closing=Some(generation);
                Event::UserEvent(Message::FinishClose(generation))
            }
            Event::UserEvent(Message::Menu(id)) if !admitted=>{
                if matches!(id.as_str(),"lock"|"quit"|"emergency"){*flow=ControlFlow::ExitWithCode(1);}
                return;
            }
            _ if !admitted&&!matches!(event,Event::NewEvents(StartCause::Init))=>return,
            other=>other,
        };
        // Translate only a fully released, current foreground choice. Keep
        // the old WebView generation out of every path through this window.
        let compact_event=match (&event,panel.as_mut()){
            (Event::WindowEvent{window_id,event,..},Some(p)) if *window_id==p.id()=>p.event(event),
            (Event::UserEvent(Message::Native(raw,_)),Some(p)) if raw.len()<512&&raw.contains("compactPick")=>
                serde_json::from_str::<Value>(raw).map_or(Outcome::Stay,|r|p.click(&r)),
            _=>Outcome::Stay,
        };
        if managed&&view.is_none()&&compact_event==Outcome::Close{
            // Only an explicit dismissal, never a failed paint or loss of focus.
            // Any uncertainty remains visible on a later, unmasked mount.
            let _=media.check_sound_before_close(session);
        }
        // Decide before any close handler clears volatile state. A stopped
        // transfer, retained result or active shortcut may still need this host.
        let releasable=managed&&!media.destination_active()&&session.clean_workspace()&&!media.has_local_work()&&inbox.can_retire()&&
            !keys.in_use()&&peer.can_retire()&&pointer.deadline().is_none()&&
            players.deadline().is_none()&&actions.deadline().is_none()&&cable.deadline().is_none();
        if grace.deadline().is_some() {
            // Only retire after ordinary application events have had a chance
            // to reopen, lock or otherwise invalidate the quiet interval.
            let quiet=releasable && view.is_none() && panel.is_none() && closing.is_none() &&
                !matches!(event,Event::UserEvent(Message::Menu(_)|Message::Key(_)|Message::Compact(..)));
            if matches!(event,Event::MainEventsCleared){
                let decision=Instant::now();
                if grace.release(generation,quiet,decision){
                    if warm_probe&&!retention.released(generation,decision){*flow=ControlFlow::ExitWithCode(1);return;}
                    retire=true;*flow=ControlFlow::Exit;return;
                }
            }else if !quiet{
                grace.cancel();
            }
            if let Some(at)=grace.deadline(){*flow=ControlFlow::WaitUntil(at);}
        }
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
            Outcome::Close|Outcome::Interrupted=>{
                if let Some(mut p)=panel.take(){p.cancel(&mut media,session);}
                if releasable&&view.is_none()&&!testing &&
                    grace.closed(profile,compact_event==Outcome::Close||profile==Mode::Light,generation,Instant::now()){
                    retire=true;*flow=ControlFlow::Exit;return;
                }
                Event::MainEventsCleared
            }
            Outcome::Open(page) if !session.private_context()=>Event::UserEvent(Message::Menu(page.into())),
            _=>event,
        };
        let event=match event{
            Event::UserEvent(Message::Compact(epoch,guard,_)) if epoch==generation&&guard==service_gate.epoch()
                &&view.is_some()&&session.call(json!({"type":"foreground"})).is_ok_and(|r|r["active"]==true)=>
                Event::UserEvent(Message::Menu("compact".into())) ,
            Event::UserEvent(Message::Key(raw))=>match keys.hot(raw,session,!media.capturing()&&peer.deadline().is_none()){
                Some("emergency")=>Event::UserEvent(Message::Menu("emergency".into())),
                Some("uncertain")=>{
                    tell(&view,keys.profile());
                    tell(&view,json!({"type":"error","message":"无法核对来源，已取消唤起。请使用菜单栏或托盘。"}));
                    Event::MainEventsCleared
                },
                Some("home")=>{
                    let context=keys.profile();
                    if context["profile"]["private"]==true{
                        inbox.end();peer.stop(true);media.stop(session,true);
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
                trace.note(Phase::Loop);
                if !testing {
                    session.watch_lifecycle();
                    menu = tray(proxy.clone(),interrupts.clone()).ok();
                    if !session.monitored&&let Some(icon)=&menu{
                        let _=icon.set_tooltip(Some("轻遥 · 会话保护未就绪，请手动锁定"));
                    }
                    if session.monitored&&menu.is_some()&&mode.as_deref()==Some("--tray"){return;}
                    if worker&&(menu.is_none()||!session.monitored){*flow=ControlFlow::ExitWithCode(1);return;}
                } else {
                    if let Some(t)=trial.as_ref() && t.sample("baseline").is_err(){*flow=ControlFlow::ExitWithCode(1);return;}
                    for scale in [90,100,200]{
                        if let Err(e)=Panel::open(target,scale,false).and_then(|mut p|p.verify()){
                            eprintln!("Hidden compact panel check failed: {e}");
                            *flow=ControlFlow::ExitWithCode(1);
                            return;
                        }
                    }
                    trace.note(Phase::PanelsReady);
                    eprintln!("Native compact panel: 3 sizes, 5 destinations, no focus or hardware");
                }
                if worker{
                    let sender=proxy.clone();
                    let stop_peer=peer.cancel.clone();
                    let stop_status=inbox.shutoff.clone();
                    let stop_assistant=inbox.abort.clone();
                    let stop=service_gate.clone();
                    let revoke=audio_guard.clone();
                    let cancel=barrier.clone();
                    if resident::ready(testing,warm_probe,move|accepted|{
                        if matches!(accepted,Supervisor::Lost|Supervisor::Pause){stop_assistant.stop();stop_status.revoke();stop_peer.revoke();stop.revoke();revoke.revoke();cancel.cancel();}
                        let _=sender.send_event(Message::Supervisor(accepted));
                    }).is_err(){*flow=ControlFlow::ExitWithCode(1);}
                    return;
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
                if let Some(report)=cable.stop(session,"窗口已失焦，已停止转接"){tell(&view,report);}
                if let Some(report)=pointer.stop(session,"已失焦，停止指针控制"){tell(&view,report);}
                if let Some(report)=players.stop(session,"失焦已断开，请在原播放器核对"){tell(&view,report);}
                if let Some(report)=actions.stop(false){tell(&view,report);}
                session.cancel_unlock();session.cancel_correction();
                inbox.invalidate();
                keys.forget_context();tell(&view,keys.profile());
                if let Some(report)=keys.stop(session,"窗口失焦，已停止观察"){tell(&view,report);}
                keys.purge_counts();
                if peer.deadline().is_some() {
                    peer.stop(false);
                    tell(&view, peer.state());
                }
                media.close_group();
                if media.destination_active(){
                    media.leave_destination(session);
                    if !session.private_context(){tell(&view,media.state());}
                }
                let had_battery = media.forget_battery(session);
                if media.needs_foreground() {
                    media.stop(session, session.no_retention());
                    if !session.private_context(){tell(&view, media.state());}
                } else if had_battery&&!session.private_context(){tell(&view, media.state());}
                if session.no_retention() {
                    tell(&view,session.wipe_private());
                }
            }
            Event::WindowEvent{window_id,event:WindowEvent::Destroyed,..} if view.as_ref().is_some_and(|v|v.window.id()==window_id)=>{
                service_gate.revoke();inbox.end();peer.stop(true);actions.stop(true);
                pointer.stop(session,"窗口已销毁");players.stop(session,"窗口已销毁");cable.stop(session,"窗口已销毁");
                keys.stop(session,"窗口已销毁");keys.purge_counts();keys.forget_context();
                media.stop(session,session.no_retention());session.end_view();
                closing=None;view.take();
                if menu.is_none()&&!testing{
                    display(&mut view,&mut generation);
                    if view.is_none(){*flow=ControlFlow::ExitWithCode(1);}
                }
            }
            Event::UserEvent(Message::FinishClose(epoch))
                if closing==Some(epoch)&&view.as_ref().is_some_and(|v|v.generation==epoch)=>{
                service_gate.revoke();
                media.stop(session, session.no_retention());
                keys.stop(session,"窗口关闭，已停止观察");keys.purge_counts();
                peer.stop(true);
                keys.forget_context();
                actions.stop(true);
                cable.stop(session,"窗口关闭");
                pointer.stop(session,"窗口关闭");
                players.stop(session,"窗口关闭");
                inbox.end();
                if let Some(v)=view.as_ref()&&v.pending.load(std::sync::atomic::Ordering::Acquire)>0{
                    closing=Some(v.generation);
                    return;
                }
                closing=None;
                if hold_temporary_input(&view,session){return;}
                // A missing tray is never a reason to drop unsaved data.
                if !releasable&&!testing&&menu.is_none()&&(session.unsaved_content()||media.has_local_work()){
                    if !session.private_context(){tell(&view, media.state());}
                    tell(&view,json!({"type":"error","message":"托盘不可用。请先处理草稿，或主动退出轻遥。"}));
                    return;
                }
                session.end_view();
                view.take();
                if let Some(t)=trial.as_mut() {
                    if t.close(Instant::now()).is_err(){*flow=ControlFlow::ExitWithCode(1);return;}
                    if let Some(tick)=t.next(){*flow=ControlFlow::WaitUntil(tick);}
                    return;
                }
                let closed_at=Instant::now();
                if grace.closed(profile,releasable,generation,closed_at){
                    retire=true;*flow=ControlFlow::Exit;return;
                }
                if warm_probe && !(inspect_close&&verified_closes<2) {
                    if let Some(due)=grace.deadline()
                        &&retention.close(generation,closed_at)
                        &&workspace::send(workspace::CLOSED,generation).is_ok(){
                        *flow=ControlFlow::WaitUntil(due);
                    }else{*flow=ControlFlow::ExitWithCode(1);}
                    return;
                }
                if inspect_close&&verified_closes<2{
                    let intact=if verified_closes==0{
                        session.scratch=="last synthetic edit"&&!session.locked
                    }else{session.locked};
                    if !intact||grace.deadline().is_some(){*flow=ControlFlow::ExitWithCode(1);return;}
                    if session.locked&&session.tray_unlock().is_err(){*flow=ControlFlow::ExitWithCode(1);return;}
                    session.clear_draft();
                    verified_closes+=1;
                    display(&mut view,&mut generation);
                    if view.is_none(){*flow=ControlFlow::ExitWithCode(1);}
                    return;
                }
                if menu.is_none() { *flow = ControlFlow::Exit; }
            }
            #[cfg(target_os = "macos")]
            Event::Reopen { .. } if !testing => {
                grace.cancel();
                if panel.as_ref().is_some_and(Panel::standby_panel)&&let Some(mut p)=panel.take(){p.cancel(&mut media,session);}
                display(&mut view, &mut generation);
                if view.is_some(){panel.take();}else if let Some(p)=panel.as_mut(){p.warn();}
            },
            Event::UserEvent(Message::Menu(id)) => {
                if !handoff && panel.as_ref().is_some_and(Panel::standby_panel)&&let Some(mut p)=panel.take(){
                    p.cancel(&mut media,session);
                }
                if id=="compact" {
                    if hold_temporary_input(&view,session){return;}
                    if closing.is_some()||view.as_ref().is_some_and(|v|v.pending.load(std::sync::atomic::Ordering::Acquire)>0){
                        tell(&view,json!({"type":"error","message":"还有输入未完成，请稍后再试"}));
                        return;
                    }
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
                            inbox.end();media.leave_destination(session);media.close_group();session.end_view();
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
                service_gate.revoke_speech();
                if media.speech_active(){
                    let _=media.stop_reading(session);
                    if !session.private_context(){tell(&view,media.state());}
                }
                if matches!(id.as_str(),"lock"|"quit"|"emergency"){panel.take();}
                if let Some(report)=cable.stop(session,"已停止声音转接"){tell(&view,report);}
                if let Some(report)=pointer.stop(session,"菜单操作，已停止指针控制"){tell(&view,report);}
                if let Some(report)=players.stop(session,"已停止控制"){tell(&view,report);}
                if let Some(report)=actions.stop(true){tell(&view,report);}
                if let Some(report)=keys.stop(session,"菜单操作，已停止观察"){tell(&view,report);}
                keys.purge_counts();
                if matches!(id.as_str(),"emergency"|"lock"|"quit"){inbox.end();}else{inbox.invalidate();}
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
                    session.inventory.end();
                    keys.forget_context();tell(&view,keys.profile());
                    if id == "lock" {
                        if let Some(v)=&view{v.window.set_visible(false);}
                        closing=None;
                        view.take();
                    }
                    media.stop(session, session.no_retention());
                    let _ = session.handle(&json!({"type":id}));
                    if id=="lock"&&menu.is_none()&&!testing{display(&mut view,&mut generation);}
                    tell(&view, json!({"type":"refresh","message":media.emergency_note(session)}));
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
            Event::UserEvent(Message::Browser(epoch, msg, pending,entered,service_epoch,speech_epoch,peer_epoch))
                if view.as_ref().is_some_and(|v| v.generation == epoch) =>
            {
                if pending.fetch_sub(1,std::sync::atomic::Ordering::AcqRel)==1&&closing==Some(epoch){
                    let _=proxy.send_event(Message::FinishClose(epoch));
                }
                let Ok(request) = serde_json::from_str::<Value>(&msg) else {
                    return;
                };
                let Some(seq) = request["seq"].as_u64() else {
                    return;
                };
                trace.note(Phase::IpcDispatched);
                let first_save=testing && request["type"]=="save" && trace.begin_save();
                if testing && request["type"]=="dictionary_sample"{trace.note(Phase::DictionarySample);}
                let ready=testing&&request["type"]=="mounted"&&request["ready"]==true;
                if mode.as_deref()==Some("--self-test") && let Some(v)=view.as_ref(){
                    // The first request number is local to a document. A
                    // replacement page could otherwise restart the same test.
                    if seq==1 && v.document.probing.get() {
                        eprintln!("Workspace self-test restarted during reload");
                        *flow=ControlFlow::ExitWithCode(1);return;
                    }
                    // Exercise the actual browser reload path in the isolated
                    // test only. The synthetic prepare is always refused.
                    if request["type"]=="soundcheck_prepare"&&v.document.begin_probe()&&v.web.reload().is_err(){
                        eprintln!("Workspace reload test failed to start");
                        *flow=ControlFlow::ExitWithCode(1);return;
                    }
                    if ready{
                        if !v.document.rejected_reload.get(){
                            eprintln!("Workspace reload guard not observed");
                            *flow=ControlFlow::ExitWithCode(1);return;
                        }
                        eprintln!("Workspace reload blocked in the original view");
                    }
                }
                if ready {
                    #[cfg(windows)]
                    if crate::raw_input::verify_idle().is_err(){
                        eprintln!("Raw Input self-test: keyboard slot unavailable after view initialization");
                        *flow=ControlFlow::ExitWithCode(1);return;
                    }
                    // The event itself may have taken us past the original cutoff.
                    if expired(){*flow=ControlFlow::ExitWithCode(1);return;}
                    trace.note(Phase::Mounted);
                }
                if testing{eprintln!("Offline IPC step {seq}");}
                // Keep console blocking separate from the timed work.
                let after_step=first_save.then(Instant::now);
                if testing && request["type"]=="failed_test"{
                    eprintln!("Offline WebView check failed at {}",request["step"].as_str()
                        .filter(|s|s.len()<64&&s.bytes().all(|x|x.is_ascii_alphanumeric()||x==b'-'||x==b'_')).unwrap_or("ipc"));
                    *flow=ControlFlow::ExitWithCode(1);return;
                }
                if request["type"] == "mounted" {
                    if !testing && request["ready"]==true && closing!=Some(epoch)
                        &&let Some(warning)=media.sound_warning(session){
                        tell(&view,warning);
                    }
                    if ready {
                        if worker_test || trial.is_some(){
                            if trial.as_ref().is_some_and(|t|t.sample("open").is_err()){*flow=ControlFlow::ExitWithCode(1);return;}
                            if warm_probe && !(inspect_close&&verified_closes<2) && workspace::send(workspace::OPEN,epoch).is_err(){*flow=ControlFlow::ExitWithCode(1);return;}
                            if worker_ready==Some(epoch){*flow=ControlFlow::ExitWithCode(1);return;}
                            worker_ready=Some(epoch);
                            closing=Some(epoch);
                            if proxy.send_event(Message::FinishClose(epoch)).is_err(){*flow=ControlFlow::ExitWithCode(1);return;}
                            if inspect_close&&verified_closes<2{
                                let last=if verified_closes==0{
                                    json!({"seq":0,"type":"draft","editorView":session.view.to_string(),"text":"last synthetic edit","before":"","edit":session.edit.to_string()})
                                }else{
                                    json!({"seq":0,"type":"lock"})
                                };
                                pending.fetch_add(1,std::sync::atomic::Ordering::AcqRel);
                                if proxy.send_event(Message::Browser(epoch,last.to_string(),pending.clone(),barrier.current(),service_gate.epoch(),service_gate.speech_epoch(),peer.cancel.epoch())).is_err(){*flow=ControlFlow::ExitWithCode(1);}
                            }
                            return;
                        }
                        println!("MoteShift desktop self-test: pages, IPC, editor, commands, tasks, privacy, lock");
                        outcome=0;
                        *flow = ControlFlow::Exit;
                    }
                    return;
                }
                let sender = proxy.clone();
                let before = peer.deadline().is_some();
                let had_stream=media.streaming();
                let had_destination=media.destination_active();
                let forward = proxy.clone();
                let cmd=request["type"].as_str().unwrap_or("");
                if cmd=="draft_declined"||cmd=="draft"&&(!session.draft_origin(&request)||
                    session.no_retention()&&(service_epoch!=service_gate.epoch()||(!testing&&
                    !session.call(json!({"type":"foreground"})).is_ok_and(|v|v["active"]==true)))){

                    tell(&view,json!({"seq":seq,"error":"原编辑已处理或已失效，请核对本机草稿"}));
                    return;
                }
                // A status read after a lost reply must not stop a new
                // player, routine or pointer task in the input router.
                if cmd=="resident_status"{
                    let result=(||{
                        if session.private_context()||!session.draft_origin(&request)||request["revision"]!=session.revision||
                            closing==Some(epoch)||(!testing&&session.call(json!({"type":"foreground"}))?["active"]!=true){
                            return Err("请在已解锁的主窗口核对");
                        }
                        session.light_pref=Some(resident::enabled(&dir)?);
                        Ok(json!({"nextLight":session.light_pref,"editorView":session.view.to_string(),"revision":session.revision}))
                    })();
                    tell(&view,match result{Ok(data)=>json!({"seq":seq,"data":data}),Err(reason)=>json!({"seq":seq,"error":reason})});
                    return;
                }
                if cmd=="private_erase"{
                    let result=if closing==Some(epoch)||entered!=barrier.current()||service_epoch!=service_gate.epoch(){
                        Err("原草稿已变化")
                    }else{
                        session.handle(&request)
                    };
                    tell(&view,match result{Ok(data)=>json!({"seq":seq,"data":data}),Err(reason)=>json!({"seq":seq,"error":reason})});
                    return;
                }
                if cmd=="draft_check"{
                    let result=media.draft_check(session,&request,||entered==barrier.current()&&
                        service_epoch==service_gate.epoch()&&closing!=Some(epoch));
                    tell(&view,match result{Ok(data)=>json!({"seq":seq,"data":data}),Err(reason)=>json!({"seq":seq,"error":reason})});
                    return;
                }
                // A locked view may only reach the masked session dispatcher.
                // Emergency still traverses every module to stop live work.
                if session.locked && cmd!="emergency" {
                    let mut reply = match session.handle(&request) {
                        Ok(data) => json!({"seq":seq,"data":data,"page":opening}),
                        Err(reason)=>json!({"seq":seq,"error":reason}),
                    };
                    media.flag_sound_warning(session,&mut reply);
                    tell(&view,reply);
                    return;
                }
                // No dictation segment, service or cross-machine participant
                // may be active for a local aggregate-only microphone check.
                if cmd=="soundcheck_drop"{
                    let result=media.sound_drop(session,&request);
                    tell(&view,json!({"seq":seq,"data":result}));
                    return;
                }
                if cmd!="soundcheck_confirm"&&!sound_compatible(cmd)&&
                    let Some(closed)=media.retire_sound_preview(session)&&!session.private_context(){
                    tell(&view,closed);
                }
                if matches!(cmd,"soundcheck_prepare"|"soundcheck_confirm"){
                    let result=if entered!=barrier.current()||closing==Some(epoch)||service_epoch!=service_gate.epoch()||
                        before||keys.deadline().is_some()||inbox.busy()||cable.deadline().is_some()||
                        pointer.deadline().is_some()||players.deadline().is_some()||actions.deadline().is_some(){
                        Err("请先结束验键、双机和其他操作")
                    }else{
                        media.entered=service_epoch;
                        media.sound_request(session,&request)
                    };
                    if result.is_err(){
                        if cmd=="soundcheck_confirm"{media.reject_sound_preview(session,&request);}
                        // A failed status read on prepare has no new token.
                        // It still needs a warning after the dialog is gone.
                        if let Some(warning)=media.sound_warning(session){tell(&view,warning);}
                    }
                    tell(&view,match result{Ok(data)=>json!({"seq":seq,"data":data}),Err(reason)=>json!({"seq":seq,"error":reason})});
                    if let Some(next)=media.deadline(){*flow=ControlFlow::WaitUntil(next);}
                    return;
                }
                // A late token-scoped cleanup belongs to its original job.
                // It cannot cancel this check or authorize any new task.
                if media.sound_busy()&&!sound_compatible(cmd){
                    tell(&view,json!({"seq":seq,"error":"请先关闭遥控器试音"}));return;
                }
                if cmd=="peer_decline"{
                    peer.decline_draft(&request);
                    tell(&view,json!({"seq":seq,"data":Value::Null}));return;
                }
                if cmd=="peer_letter_drop"{
                    peer.drop_letter(&request);
                    tell(&view,json!({"seq":seq,"data":Value::Null}));return;
                }
                let draft_turn=match media.reserve_draft(session,&request){
                    Ok(permit)=>permit,
                    Err(reason)=>{tell(&view,json!({"seq":seq,"error":reason}));return;}
                };
                peer.entered=peer_epoch;
                let cancelled=entered!=barrier.current();
                if cmd=="peer_stop_letter"{
                    let result=peer.stop_letter(session,&request);
                    tell(&view,match result{Ok(data)=>json!({"seq":seq,"data":data}),Err(reason)=>json!({"seq":seq,"error":reason})});
                    return;
                }
                if matches!(cmd,"peer_letter_review"|"peer_adopt"|"peer_discard"){
                    let live=||entered==barrier.current()&&service_epoch==service_gate.epoch()&&closing!=Some(epoch);
                    let result=if !live()||!media.command_ready()||keys.deadline().is_some()||inbox.busy()||
                        cable.deadline().is_some()||pointer.deadline().is_some()||players.deadline().is_some()||actions.deadline().is_some(){
                        peer.drop_letter(&request);
                        Err("请先结束其他操作，再核对来稿")
                    }else if let Some(grant)=draft_turn{
                        media.append_letter(session,&request,grant,live,|s|peer.letter_request(s,&request,live))
                    }else{
                        peer.letter_request(session,&request,live)
                    };
                    tell(&view,match result{Ok(data)=>json!({"seq":seq,"data":data}),Err(reason)=>json!({"seq":seq,"error":reason})});
                    return;
                }
                if cmd=="speak" && (cancelled||service_epoch!=service_gate.epoch()||speech_epoch!=service_gate.speech_epoch()){
                    tell(&view,json!({"seq":seq,"error":"旧的朗读请求已取消"}));
                    return;
                }
                let mut speech_stop=Ok(());
                if media.speech_active() && matches!(cmd,"live_prepare"|"live_confirm"|"voice_start"|"voice_begin"|"voice_retake"|"speak"|"peer_stop"|"ime_begin"|"cable_start"|"cable_link"
                    |"draft"|"undo_draft"|"clear_draft"|"voice_adopt"|"voice_group_adopt"|"correct_apply"|"voice_leave"|"compact_open"
                    |"standby_open"|"vault_remove"|"vault_save"|"destination_list"|"voice_group"|"peer_select"|"peer_receive"|"peer_preview"
                    |"peer_invite"|"peer_pair"|"peer_offer"|"peer_collect"|"rewrite"|"service_probe"|"task_confirm"){
                    speech_stop=media.stop_reading(session);
                    if !session.private_context(){tell(&view,media.state());}
                }
                if matches!(cmd,"lock"|"emergency"|"private"|"save"|"import_apply"|"rollback"){inbox.end();session.inventory.end();}
                if cmd=="snapshot"&&!testing&&(!session.monitored||!session.inventory.watching){
                    session.watch_lifecycle();
                    if session.monitored&&let Some(icon)=menu.as_ref(){let _=icon.set_tooltip(Some("轻遥 · 本机"));}
                }
                // Passive refreshes and delayed acknowledgements cannot stop other work.
                if cmd=="correct_drop"{
                    let _=session.handle(&request);
                    tell(&view,json!({"seq":seq,"data":Value::Null}));
                    return;
                }
                if cmd=="tts_unlist"{
                    media.clear_outputs(&request);
                    tell(&view,json!({"seq":seq,"data":Value::Null}));
                    return;
                }
                if cmd=="tts_drop"{
                    media.clear_speech_preview(&request);
                    tell(&view,json!({"seq":seq,"data":Value::Null}));
                    return;
                }
                if cmd=="live_pulse"{
                    if closing!=Some(epoch)&&!cancelled&&service_epoch==service_gate.epoch()
                        &&media.stream_ack(session,&request)&&!session.private_context(){tell(&view,media.state());}
                    tell(&view,json!({"seq":seq,"data":Value::Null}));
                    return;
                }
                if cmd=="inventory_drop"{
                    session.inventory.drop_token(&request);
                    tell(&view,json!({"seq":seq,"data":Value::Null}));
                    return;
                }
                if cmd=="battery_drop"{
                    if media.battery_drop(session,&request)&&!session.private_context(){tell(&view,media.state());}
                    tell(&view,json!({"seq":seq,"data":Value::Null}));
                    return;
                }
                if cmd=="editor_drop"{
                    media.editor_drop(&request);
                    tell(&view,json!({"seq":seq,"data":Value::Null}));
                    return;
                }
                if cmd=="live_drop"{
                    media.drop_stream_prompt(session,&request);
                    if had_stream&&!media.streaming()&&!session.private_context(){tell(&view,media.state());}
                    tell(&view,json!({"seq":seq,"data":Value::Null}));
                    return;
                }
                if cmd=="voice_unlist"{
                    media.forget_inputs(session,&request);
                    tell(&view,json!({"seq":seq,"data":Value::Null}));
                    return;
                }
                if cmd=="ime_drop"{
                    media.dismiss_input(&request);
                    tell(&view,json!({"seq":seq,"data":Value::Null}));
                    return;
                }
                if cmd=="task_watch_cancel"{
                    // The scoped notice was retired at IPC entry. A late
                    // acknowledgement must not cancel a new app review.
                    inbox.expire(session);
                    tell(&view,json!({"seq":seq,"data":Value::Null}));return;
                }
                if cmd=="segments_drop"{
                    media.drop_cleanup(&request);
                    tell(&view,json!({"seq":seq,"data":Value::Null}));
                    return;
                }
                if cmd=="task_open_drop"{
                    inbox.drop_open(&request);
                    tell(&view,json!({"seq":seq,"data":Value::Null}));
                    return;
                }
                if cmd=="task_window_drop"{
                    inbox.drop_window(&request);
                    tell(&view,json!({"seq":seq,"data":Value::Null}));
                    return;
                }
                if cmd=="task_command_drop"{
                    inbox.drop_command(&request);
                    tell(&view,json!({"seq":seq,"data":Value::Null}));
                    return;
                }
                if cmd=="task_drop" {
                    inbox.discard_preview(&request);
                    tell(&view,json!({"seq":seq,"data":Value::Null}));
                    return;
                }
                if cmd=="voice_offer_drop"{
                    if media.drop_launch(session,&request)&&!session.private_context(){tell(&view,media.state());}
                    tell(&view,json!({"seq":seq,"data":Value::Null}));return;
                }
                if cmd=="voice_handoff"{
                    // HID changes cancel the input barrier even for computer
                    // audio. The service epoch and scoped offer own this stop.
                    let response=if service_epoch!=service_gate.epoch()||closing==Some(epoch){
                        Err("启动已取消")
                    }else{media.handoff_voice(session,&request)};
                    if response.is_err() {
                        media.drop_launch(session,&request);
                        if !session.private_context(){tell(&view,media.state());}
                    }
                    tell(&view,match response{Ok(data)=>json!({"seq":seq,"data":data}),Err(reason)=>json!({"seq":seq,"error":reason})});
                    return;
                }
                if cmd=="hotwords_drop"{
                    media.drop_words(&request);
                    tell(&view,json!({"seq":seq,"data":Value::Null}));return;
                }
                if cmd=="history_validate"{
                    let answer=if cancelled||closing==Some(epoch)||service_epoch!=service_gate.epoch(){
                        Err("历史查看已取消")
                    }else{media.validate_history(session,&request)};
                    tell(&view,match answer{Ok(data)=>json!({"seq":seq,"data":data}),Err(reason)=>json!({"seq":seq,"error":reason})});
                    return;
                }
                if cmd=="prompt_drop"{
                    media.drop_prompt(&request);
                    tell(&view,json!({"seq":seq,"data":Value::Null}));return;
                }
                if cmd=="history_drop"{
                    media.drop_history(&request);
                    tell(&view,json!({"seq":seq,"data":Value::Null}));return;
                }
                if cmd=="switch_drop"{
                    media.drop_switch(&request);
                    tell(&view,json!({"seq":seq,"data":Value::Null}));return;
                }
                if cmd=="restore_drop"{
                    media.drop_restore(&request);
                    tell(&view,json!({"seq":seq,"data":Value::Null}));return;
                }
                if cmd=="dictionary_drop"{
                    media.drop_dictionary(&request);
                    tell(&view,json!({"seq":seq,"data":Value::Null}));return;
                }
                if cmd=="equipment_drop"{
                    media.drop_equipment(&request);
                    tell(&view,json!({"seq":seq,"data":Value::Null}));
                    return;
                }
                if cmd=="update_drop" {
                    media.drop_update(&request);
                    tell(&view,json!({"seq":seq,"data":Value::Null}));
                    return;
                }
                if cmd=="practice_report"{
                    media.entered=service_epoch;
                    let data=if cancelled||service_epoch!=service_gate.epoch()||before||closing==Some(epoch)||inbox.busy()||media.capturing(){
                        Err("请先结束当前操作，再核对验键结果")
                    }else{keys.report(session,&request).and_then(|sample|media.key_report(session,sample))};
                    tell(&view,match data{Ok(data)=>json!({"seq":seq,"data":data}),Err(reason)=>json!({"seq":seq,"error":reason})});
                    return;
                }
                if matches!(cmd,"task_hints"|"draft_painted"|"diagnostic_drop"){
                    let result=if cmd=="task_hints"{inbox.hints(session)}else{
                        media.report_action(session,&request)
                    };
                    let reply=match result{
                        Ok(data)=>json!({"seq":seq,"data":data}),
                        Err(reason)=>json!({"seq":seq,"error":reason}),
                    };
                    tell(&view,reply);
                    return;
                }
                // A local switch cannot borrow the handle list of a peer,
                // pointer, assistant or draft destination, or stop their work.
                if matches!(cmd,"switch_list"|"switch_focus"){
                    let excluded=before||inbox.busy()||keys.deadline().is_some()||actions.deadline().is_some()||
                        pointer.deadline().is_some()||players.deadline().is_some()||cable.deadline().is_some();
                    let reply=if cancelled||closing==Some(epoch)||service_epoch!=service_gate.epoch(){
                        Err("本次选择已失效，请重新读取")
                    }else if excluded{
                        Err("请先结束双机连接、待办定位或当前控制操作")
                    }else{
                        media.entered=service_epoch;
                        media.switch_request(session,&request)
                    };
                    tell(&view,match reply{Ok(data)=>json!({"seq":seq,"data":data}),Err(reason)=>json!({"seq":seq,"error":reason})});
                    return;
                }
                if matches!(cmd,"segments_review"|"segments_apply"){
                    let result=if cancelled||closing==Some(epoch)||service_epoch!=service_gate.epoch()||before||
                        keys.deadline().is_some()||inbox.busy()||cable.deadline().is_some()||
                        pointer.deadline().is_some()||players.deadline().is_some()||actions.deadline().is_some(){
                        media.drop_cleanup(&request);
                        Err("请先结束其他控制操作")
                    }else{
                        media.entered=service_epoch;
                        media.cleanup_request(session,&request)
                    };
                    tell(&view,match result{Ok(data)=>json!({"seq":seq,"data":data}),Err(reason)=>json!({"seq":seq,"error":reason})});
                    return;
                }
                if cmd=="apps"{
                    let result=crate::inbox::Inbox::available_apps(session);
                    tell(&view,match result{Ok(data)=>json!({"seq":seq,"data":data}),Err(reason)=>json!({"seq":seq,"error":reason})});
                    return;
                }
                if matches!(cmd,"task_open_prepare"|"task_open_confirm"){
                    let result=if cancelled||closing==Some(epoch)||service_epoch!=service_gate.epoch()||before||
                        keys.deadline().is_some()||!media.command_ready()||cable.deadline().is_some()||
                        pointer.deadline().is_some()||players.deadline().is_some()||actions.deadline().is_some(){
                        inbox.drop_open(&request);
                        Err("请先结束验键、听写、双机或控制操作")
                    }else{
                        let actions=barrier.clone();
                        let services=service_gate.clone();
                        inbox.open_request(session,&request,move||entered==actions.current()&&service_epoch==services.epoch())
                    };
                    tell(&view,match result{Ok(data)=>json!({"seq":seq,"data":data}),Err(reason)=>json!({"seq":seq,"error":reason})});
                    return;
                }
                if !matches!(cmd,"task_list"|"task_hints"|"snapshot"|"voice_state"|"key_profile"|"shortcut_state"){
                    inbox.forget_open();
                }
                // These local requests must see existing work before the
                // generic input router retires an incompatible mode.
                if let Some(action)=LocalSettings::parse(cmd,&request){
                    let stale=cancelled||service_epoch!=service_gate.epoch()||closing==Some(epoch);
                    let busy=before||keys.deadline().is_some()||inbox.busy()||
                        actions.deadline().is_some()||pointer.deadline().is_some()||players.deadline().is_some()||
                        cable.deadline().is_some()||media.battery_busy();
                    let result=(||{
                        action.admit(stale,busy,!inbox.can_retire())?;
                        if action==LocalSettings::Example{return session.handle(&request);}
                        media.entered=service_epoch;
                        if action==LocalSettings::Hotwords{return media.review_words(session,&request);}
                        if action==LocalSettings::VoiceOffer{return media.offer_voice(session,&request);}
                        if action==LocalSettings::History{
                            let response=media.history_request(session,&request)?;
                            if response["operation"]=="append"&&!session.private_context(){tell(&view,media.state());}
                            return Ok(response);
                        }
                        if action==LocalSettings::Equipment{
                            let notify=proxy.clone();
                            return media.inspect_audio(session,&request,move|reply|{let _=notify.send_event(Message::Equipment(reply));});
                        }
                        let result=if matches!(action,LocalSettings::Prompt|LocalSettings::PromptWrite){media.prompt_request(session,&request)?}
                            else if matches!(action,LocalSettings::BackupRead|LocalSettings::BackupWrite){media.backup_request(session,&request)?}
                            else if matches!(action,LocalSettings::DictionaryReview|LocalSettings::DictionarySave){media.dictionary_request(session,&request)?}
                            else if action==LocalSettings::Workflow{media.workflow_default(session,&request)?}
                            else{media.recognizer_point(session,&request)?};
                        if action==LocalSettings::BackupWrite{keys.purge_counts();keys.forget_context();}
                        if action.changes_defaults(){
                            inbox.end();session.inventory.end();
                            tell(&view,media.state());
                        }
                        Ok(result)
                    })();
                    tell(&view,match result{Ok(data)=>json!({"seq":seq,"data":data}),Err(reason)=>json!({"seq":seq,"error":reason})});
                    return;
                }
                if inbox.choosing_window()&&!matches!(cmd,"task_window_review"|"task_window_focus"|"task_window_begin"|"task_window_list"|"task_list"|"voice_state"|"snapshot"|"key_profile"|"shortcut_state"){
                    inbox.forget_windows();
                }
                if matches!(cmd,"task_window_begin"|"task_window_list"|"task_window_review"|"task_window_focus"){
                    let result=if cancelled||closing==Some(epoch)||service_epoch!=service_gate.epoch()||before||
                        keys.deadline().is_some()||!media.command_ready()||cable.deadline().is_some()||
                        pointer.deadline().is_some()||players.deadline().is_some()||actions.deadline().is_some(){
                        Err("请先结束验键、听写、双机或控制操作")
                    }else{inbox.window_request(session,&request)};
                    tell(&view,match result{Ok(data)=>json!({"seq":seq,"data":data}),Err(reason)=>json!({"seq":seq,"error":reason})});
                    return;
                }
                if matches!(cmd,"inventory_follow"|"inventory_refresh"){
                    let result=if cancelled||closing==Some(epoch)||service_epoch!=service_gate.epoch()||
                        before||keys.deadline().is_some()||media.needs_foreground()||inbox.busy()||
                        cable.deadline().is_some()||players.deadline().is_some()||pointer.deadline().is_some()||actions.deadline().is_some(){
                        Err("正在进行其他操作，请稍后手动核对连接")
                    }else{
                        session.handle(&request)
                    };
                    tell(&view,match result{Ok(data)=>json!({"seq":seq,"data":data}),Err(reason)=>json!({"seq":seq,"error":reason})});
                    return;
                }
                if !cmd.starts_with("routine_")&&!matches!(cmd,"snapshot"|"device"|"key_profile"|"shortcut_state"|"voice_state"|"practice_summary")
                    && let Some(report)=actions.leave_for_input(){tell(&view,report);}
                if !cmd.starts_with("player_")&&!matches!(cmd,"snapshot"|"device"|"key_profile"|"shortcut_state") &&
                    let Some(report)=players.stop(session,"已停止控制，请重新选择播放器"){tell(&view,report);}
                if !cmd.starts_with("pointer_")&&!matches!(cmd,"snapshot"|"device"|"key_profile"|"shortcut_state") &&
                    let Some(report)=pointer.stop(session,"指针控制已结束"){tell(&view,report);}
                if !cmd.starts_with("cable_")&&!matches!(cmd,"snapshot"|"device"|"key_profile"|"shortcut_state") &&
                    let Some(report)=cable.stop(session,"当前操作已变化，停止转接"){tell(&view,report);}
                // A refresh can now refer to a different physical remote, even
                // if there is still exactly one candidate in the inventory.
                if (cmd=="device" || (media.battery_busy()&&!matches!(cmd,"battery_prepare"|"battery_read"|"voice_state"|"snapshot"|"key_profile"|"shortcut_state"|"task_list"|"practice_summary")))
                    &&media.forget_battery(session)&&!session.private_context(){tell(&view,media.state());}
                if let Some(dispatch)=after_step{
                    session.save_marks=Some(crate::session::SaveMarks{dispatch:Some(dispatch),..Default::default()});
                }
                let result = (|| {
                    if closing==Some(epoch)&&!matches!(cmd,"draft"|"private"|"private_clear"|"lock"|"emergency"|"voice_cancel"|"voice_discard"|"service_stop"|"cable_stop"|"routine_stop"|"pointer_stop"|"player_stop"|"speech_stop"|"practice_stop"|"task_abort"|"peer_stop"){
                        return Err("正在关闭，本次操作未开始");
                    }
                    let remote_control=matches!(cmd,"practice_start"|"standby_open"|"live_prepare"|"live_confirm"|"cable_start")
                        ||(matches!(cmd,"voice_start"|"voice_retake")&&session.preferences.microphone=="remote");
                    if remote_control&&!session.inventory.current(&request){
                        return Err("请先在「遥控器」重新核对连接，再开始本次操作");
                    }
                    if matches!(cmd,"speak"|"live_prepare"|"live_confirm"|"voice_start"|"voice_begin"|"voice_retake"|"ime_begin"|"standby_open"|"compact_open"|"cable_start"|"cable_link"){
                        speech_stop?;
                    }
                    if matches!(cmd,"speak"|"tts_prepare"|"tts_generate"|"tts_outputs"|"tts_play") &&
                        (cancelled||service_epoch!=service_gate.epoch()||speech_epoch!=service_gate.speech_epoch()){
                        return Err("朗读已取消，请重新选择");
                    }
                    if matches!(cmd,"task_watch_help"|"task_watch_start") && (cancelled||service_epoch!=service_gate.epoch()){
                        return Err("本次状态接收已取消");
                    }
                    if matches!(cmd,"task_prepare"|"task_confirm"|"task_view_forms")&&(cancelled||service_epoch!=service_gate.epoch()){
                        return Err("本次助手操作已取消");
                    }
                    if (cmd.starts_with("task_command_")||cmd=="task_confirm"&&request.get("owner").is_some())
                        && (cancelled||service_epoch!=service_gate.epoch()||before||!media.command_ready()||keys.deadline().is_some()){
                        return Err("请先结束双机连接、听写、连续口述、返回窗口或按键观察");
                    }
                    if matches!(cmd,"peer_offer"|"peer_collect")&&(!media.command_ready()||inbox.busy()||
                        keys.deadline().is_some()||cable.deadline().is_some()||pointer.deadline().is_some()||
                        players.deadline().is_some()||actions.deadline().is_some()||cancelled||service_epoch!=service_gate.epoch()){
                        return Err("请先结束其他操作，再核对取件");
                    }
                    if matches!(cmd,"peer_offer"|"peer_preview"|"peer_confirm")&&
                        view.as_ref().is_none_or(|v|v.draft_ingress.pending(session.view)){
                        return Err("仍有输入待核对，请先回语音草稿处理");
                    }
                    if cmd.starts_with("peer_roster_")&&(inbox.busy()||media.needs_foreground()||keys.deadline().is_some()||
                        media.destination_active()||cancelled||service_epoch!=service_gate.epoch()){
                        return Err("请先结束当前收音、窗口绑定、助手任务或按键观察");
                    }
                    if cmd=="desktop_quit"{
                        if testing||session.locked||request["confirmed"]!=true||session.revision!=request["revision"]||
                           session.call(json!({"type":"foreground"}))?["active"]!=true{
                            return Err("请在主窗口核对退出操作");
                        }
                        proxy.send_event(Message::Menu("quit".into())).map_err(|_|"无法退出")?;
                        return Ok(Value::Null);
                    }
                    if matches!(cmd,"voice_begin"|"voice_finish")&&(before||keys.deadline().is_some()||inbox.busy()||cancelled||service_epoch!=service_gate.epoch()){
                        return Err("请回到轻遥前台重新核对收音");
                    }
                    if cmd.starts_with("ime_") && (before||inbox.busy()||keys.deadline().is_some()||cancelled||service_epoch!=service_gate.epoch()){
                        return Err("请回到轻遥前台，先结束双机连接、验键或助手任务");
                    }
                    if media.has_input()&&!cmd.starts_with("ime_")&&!matches!(cmd,
                        "voice_state"|"snapshot"|"device"|"key_profile"|"shortcut_state"|"lock"|"private"|"emergency"|"draft"|"voice_leave"|"save"|"rollback"|"import_apply"|"task_abort"|"task_watch_end"|"task_watch_stop"|"task_watch_cancel"|"speech_stop"|"voice_cancel"|"voice_discard"|"service_stop"|"cable_stop"|"routine_stop"|"pointer_stop"|"player_stop"|"practice_stop"|"peer_stop"){
                        return Err("请先关闭输入法临时区");
                    }
                    if cmd.starts_with("destination_") && cmd!="destination_cancel"&&
                        (before||inbox.busy()||keys.deadline().is_some()){
                        return Err("请先关闭互联，结束当前任务或按键观察");
                    }
                    if media.destination_active()&&matches!(cmd,"peer_windows"|"peer_receive"|"peer_select"|"pointer_list"|"windows"|"compact_open"|"standby_open"){
                        return Err("请先在语音草稿里解除窗口去向");
                    }
                    if cmd=="resident_save"{
                        if session.private_context()||!session.draft_origin(&request)||request["revision"]!=session.revision||
                            (!testing&&session.call(json!({"type":"foreground"}))?["active"]!=true){
                            return Err("请在已解锁的主窗口确认");
                        }
                        let current=resident::enabled(&dir)?;
                        let on=request["enabled"].as_bool().ok_or("请选择启动方式")?;
                        if cancelled||request["confirmed"]!=true||request["before"]!=current||current==on{
                            return Err("启动方式已改变，请重新核对");
                        }
                        resident::set(&dir,on)?;
                        session.light_pref=Some(resident::enabled(&dir)?);
                        // No preference or editor snapshot on this channel.
                        return Ok(json!({"nextLight":session.light_pref,"editorView":session.view.to_string(),
                            "revision":session.revision}));
                    }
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
                    media.speech_entered=speech_epoch;
                    if matches!(cmd,"battery_prepare"|"battery_read"){
                        if before||keys.deadline().is_some()||inbox.busy()||cancelled||service_epoch!=service_gate.epoch(){
                            return Err("请先结束双机、验键或助手任务");
                        }
                        let value=media.battery_request(session,&request);
                        if (cmd=="battery_prepare"||value.is_err())&&!session.private_context(){tell(&view,media.state());}
                        return value;
                    }
                    if matches!(cmd,"editor_begin"|"editor_connect"|"editor_send"){
                        if before||keys.deadline().is_some()||inbox.busy()||cancelled||service_epoch!=service_gate.epoch(){
                            return Err("请先结束其他操作，再选择编辑器");
                        }
                        let notify=proxy.clone();
                        return media.editor_request(session,&request,move|e|notify.send_event(Message::Editor(e)).is_ok());
                    }
                    if media.editor_busy()&&!matches!(cmd,"voice_state"|"snapshot"|"device"|"key_profile"|"shortcut_state"|"task_list"|"task_hints"|
                        "lock"|"private"|"private_clear"|"emergency"|"draft"|"save"|"rollback"|"import_apply"|"voice_leave"|"speech_stop"|
                        "voice_cancel"|"voice_discard"|"task_abort"|"task_watch_end"|"task_watch_cancel"|"task_watch_stop"|
                        "peer_stop"|"routine_stop"|"cable_stop"|"player_stop"|"pointer_stop"|"practice_stop"|"service_stop"){
                        return Err("请结束本次编辑器交付，稍后再试");
                    }
                    if matches!(cmd,"live_prepare"|"live_confirm"){
                        if before||keys.deadline().is_some()||inbox.busy()||cancelled||service_epoch!=service_gate.epoch(){
                            return Err("请先结束其他操作，再核对实时听写");
                        }
                        let notify=proxy.clone();
                        return media.stream_request(session,&request,move|event|notify.send_event(Message::Realtime(event)).is_ok());
                    }
                    if cmd.starts_with("tts_"){
                        if before||keys.deadline().is_some()||inbox.busy()||cancelled||service_epoch!=service_gate.epoch(){
                            return Err("请先结束连接、验键或助手任务");
                        }
                        let notify=proxy.clone();
                        return media.speech_request(session,&request,move|answer|{
                            let _=notify.send_event(Message::Generated(answer));
                        });
                    }
                    if matches!(cmd,"update_choose"|"update_prepare"|"update_confirm"){
                        if before||inbox.busy()||keys.deadline().is_some()||cancelled||service_epoch!=service_gate.epoch(){
                            return Err("请先结束当前操作，再尝试核对版本");
                        }
                        let notify=proxy.clone();
                        return media.update_request(session,&request,move|answer|{
                            let _=notify.send_event(Message::Checked(answer));
                        });
                    }
                    if service_epoch!=service_gate.epoch() && matches!(cmd,"diagnostic_export"|"diagnostic_preview"|"voice_start"|"voice_begin"|"voice_retake"|"voice_retry"|"rewrite"|"service_probe"|"vault_save"|"vault_remove"){return Err("本次请求已取消");}
                    if cmd=="service_probe" && (before||keys.deadline().is_some()||inbox.busy()){return Err("请先关闭双机连接或等待当前操作结束");}
                    if matches!(cmd,"cable_start"|"cable_list"|"cable_plan"|"cable_network"|"cable_link") && cancelled{return Err("转接已取消");}
                    if let Some(value)=cable.handle(session,&request,before||media.needs_foreground()||keys.deadline().is_some()||inbox.busy())?{
                        if matches!(cmd,"cable_start"|"cable_link"){media.close_group();}
                        return Ok(value);
                    }
                    if let Some(value)=pointer.handle(session,&request,before||media.needs_foreground()||keys.deadline().is_some()||inbox.busy(),||entered==barrier.current()&&service_epoch==service_gate.epoch()&&closing!=Some(epoch))?{return Ok(value);}
                    if let Some(value)=players.handle(session,&request,before||media.needs_foreground()||keys.deadline().is_some()||inbox.busy())?{return Ok(value);}
                    if matches!(cmd,"routine_start"|"routine_preview") && entered!=barrier.current(){return Err("操作已被取消");}
                    if let Some(value)=actions.handle(session,&request,before||media.needs_foreground()||keys.deadline().is_some()||inbox.busy())?{
                        if cmd=="routine_start"{media.close_group();}
                        return Ok(value);
                    }
                    if request["type"]=="practice_start"&&(msg.len()>1024 || !view.as_ref().is_some_and(|v|
                        v.observations.admit(&request,keys.deadline().is_none()))){
                        return Err("练习已关闭");
                    }
                    if request["type"]=="practice_start" && before{return Err("请先停止双机连接，再核对按键");}
                    let had_source=keys.has_context();
                    let can_start=||!cancelled&&entered==barrier.current()&&service_epoch==service_gate.epoch()&&
                        closing!=Some(epoch)&&view.as_ref().is_some_and(|v|v.generation==epoch&&
                          request["run"].as_u64().is_some_and(|run|v.observations.live(run)));
                    let key_reply=keys.handle(session,&request,media.capturing(),view.as_ref().map(|v|v.observations.as_ref()),can_start);
                    if had_source&&!keys.has_context(){tell(&view,keys.profile());}
                    if let Some(value)=key_reply?{return Ok(value);}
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
                    if let Some(permit)=draft_turn{
                        return media.draft_action(session,&request,permit,||entered==barrier.current()&&
                            service_epoch==service_gate.epoch()&&closing!=Some(epoch),complete);
                    }
                    if let Some(marks)=session.save_marks.as_mut(){marks.media=Some(Instant::now());}
                    if let Some(value) = media.handle(session, &request, complete)? {
                        return Ok(value);
                    }
                    session.handle(&request)
                })();
                if cmd=="lock"&&session.locked&&!testing {
                    if let Some(v)=&view{v.window.set_visible(false);}
                    closing=None;view.take();
                    if menu.is_none(){display(&mut view,&mut generation);}
                    return;
                }
                if had_stream&&!media.streaming()&&!session.private_context(){tell(&view,media.state());}
                let cancelled_picker=cmd=="destination_cancel"&&had_destination&&!media.destination_active();
                let failed_update=result.is_err()&&(cmd.starts_with("destination_")||cmd.starts_with("tts_")||cmd=="speech_stop"||
                    matches!(cmd,"save"|"voice_start"|"voice_begin"|"voice_retake"|"voice_retry"|"rewrite"|"rewrite_preview"));
                if !session.private_context()&&(cancelled_picker||failed_update){
                    tell(&view,media.state());
                }
                if result.is_err()&&cmd=="draft"&&closing==Some(epoch){
                    closing=None;
                    tell(&view,json!({"type":"error","message":"请核对最后一处草稿修改后再关闭。"}));
                }
                if before && peer.deadline().is_none() {
                    tell(&view, peer.state());
                }
                let outcome=first_save.then(||(Instant::now(),result.is_ok()));
                let mut event = match result {
                    Ok(data) => json!({"seq":seq,"data":data,"page":opening}),
                    Err(reason) => json!({"seq":seq,"error":reason}),
                };
                media.flag_sound_warning(session,&mut event);
                let queued=queue_reply(&view, event);
                if let Some((at,accepted))=outcome{
                    trace.save_report(session.save_marks.take(),at,accepted,queued);
                }
            }
            Event::UserEvent(Message::Peer(env)) => {
                if let Some(value) = peer.event(session, *env)
                    && !session.private_context()
                {
                    tell(&view, value);
                }
            }
            Event::UserEvent(Message::Inbox(reply)) => {
                let message = inbox.receive_in(session,reply);
                if !session.locked && !session.no_retention() {
                    tell(&view, json!({"type":"tasksRefresh","message":message}));
                }
            }
            Event::UserEvent(Message::Editor(event))=>{
                if let Some(reply)=media.editor_event(session,event)&&!session.private_context(){tell(&view,reply);}
            }
            Event::UserEvent(Message::Realtime(event))=>{
                if media.stream_event(session,event)&&!session.private_context(){tell(&view,media.state());}
            }
            Event::UserEvent(Message::Generated(reply))=>{
                if media.generated(session,reply)&&!session.private_context(){tell(&view,media.state());}
            }
            Event::UserEvent(Message::Equipment(reply))=>{
                if let Some(data)=media.audio_report(session,reply){tell(&view,data);}
            }
            Event::UserEvent(Message::Checked(reply))=>{
                if let Some(data)=media.checked(session,reply){
                    tell(&view,data);
                }
            }
            Event::UserEvent(Message::Media(reply)) => {
                media.complete(session, reply);
                if !session.private_context() {
                    tell(&view, media.state());
                    if let Some(next) = media.deadline() {
                        *flow = ControlFlow::WaitUntil(next);
                    }
                }
            }
            Event::UserEvent(Message::Native(raw,received)) => {
                if let Ok(msg) = serde_json::from_str::<Value>(&raw) {
                    if msg["type"]=="soundcheck"||msg["job"].as_str().is_some_and(|id|id.starts_with("meter-")){
                        if let Some(update)=media.sound_event(session,&msg,received)&&!session.private_context(){
                            tell(&view,update);
                        }
                        if let Some(next)=media.deadline(){*flow=ControlFlow::WaitUntil(next);}
                        return;
                    }
                    if let Some(report)=cable.native(session,&msg){tell(&view,report);}
                    if let Some(report)=pointer.native(session,&msg){tell(&view,report);}
                    if let Some(report)=players.native(session,&msg){tell(&view,report);}
                    if let Some(report)=actions.native(session,&msg){tell(&view,report);}
                    if msg["type"]=="error"&&!session.private_context(){tell(&view,json!({"type":"error","message":"系统未能完成所选动作，请核对状态"}));}
                    if let Some(report)=keys.native(session,&msg){
                        tell(&view,report);
                    }
                    match media.native_at(session, &msg, received,complete) {
                        Ok(true) if !session.private_context() => tell(&view, media.state()),
                        Err(message) => {
                            if !session.private_context(){tell(&view, media.state());}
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
           let Some(report)=keys.end_observation(session,"一分钟已到，观察已停止"){tell(&view,report);}
        if peer.expire() {
            tell(&view, peer.state());
        }
        if !testing
            && !matches!(flow, ControlFlow::ExitWithCode(_))
            && let Some(until) = peer.deadline().into_iter().chain(inbox.deadline()).chain(media.deadline()).chain(media.playback_tick()).chain(media.stream_tick()).chain(keys.deadline()).chain(keys.counts_deadline()).chain(actions.deadline()).chain(players.deadline()).chain(pointer.deadline()).chain(cable.deadline()).chain(grace.deadline()).min()
        {
            *flow = ControlFlow::WaitUntil(until);
        }
    })
}

#[cfg(test)]
mod local_settings_tests {
    use super::*;
    #[test]
    fn the_embedded_page_is_byte_identical_in_both_modes() -> Result<()> {
        assert_eq!(HTML.matches("/*MOTE_STYLE*/").count(), 1);
        assert_eq!(HTML.matches("/*MOTE_APP*/").count(), 1);
        for testing in [false, true] {
            let mut script = SCRIPT.to_string();
            if testing {
                script.push('\n');
                script.push_str(include_str!("../ui/selftest.js"));
            }
            let expected = HTML
                .replace("/*MOTE_STYLE*/", CSS)
                .replace("/*MOTE_APP*/", &script);
            let page = content_from(HTML, testing)?;
            assert!(page == expected);
            assert_eq!(page.contains("async function checkLocalView()"), testing);
        }
        for broken in [
            "",
            "/*MOTE_STYLE*/",
            "/*MOTE_APP*/",
            "/*MOTE_APP*//*MOTE_STYLE*/",
        ] {
            assert!(content_from(broken, false).is_err());
        }
        Ok(())
    }

    #[test]
    fn each_workspace_is_bound_to_its_first_document_until_the_view_closes() {
        for &app in WORKSPACE_DOCUMENTS {
            let view = WorkspaceDocument::default();
            assert!(!view.begin_probe());
            for wrong in [
                "",
                "https://example.invalid/",
                "file:///index.html",
                "about:blank#page",
            ] {
                assert!(!view.allow(wrong));
            }
            #[cfg(windows)]
            assert!(!view.allow("about:blank") && !view.allow("about:srcdoc"));
            #[cfg(target_os = "macos")]
            assert!(!view.allow("https://moteshift.localhost/index.html"));
            assert!(!view.allow(&format!("{app}?unexpected")));
            assert!(view.allow(app));
            assert!(!view.allow(app));
            assert!(!view.rejected_reload.get());
            assert!(view.begin_probe());
            assert!(!view.begin_probe());
            for &other in WORKSPACE_DOCUMENTS {
                if app != other {
                    assert!(!view.allow(other));
                }
            }
            assert!(!view.allow(&format!("{app}#page")));
            assert!(!view.rejected_reload.get());
            assert!(!view.allow(app));
            assert!(view.rejected_reload.get());
            assert!(!view.allow(app));
            assert!(WorkspaceDocument::default().allow(app));
        }
    }

    #[test]
    fn a_clean_close_without_this_workers_ready_signal_never_counts() {
        // Acquiring the process grant and closing an empty view is not
        // sufficient. Every inspect-close recreation needs a fresh mount.
        assert!(!worker_completed(1, None, false, 0));
        assert!(!worker_completed(2, Some(1), false, 0));
        assert!(!worker_completed(0, Some(0), false, 0));
        assert!(worker_completed(1, Some(1), false, 0));
        assert!(!worker_completed(1, Some(1), true, 0));
        assert!(!worker_completed(2, Some(2), true, 1));
        assert!(!worker_completed(3, Some(2), true, 2));
        assert!(worker_completed(3, Some(3), true, 2));
    }
    #[test]
    fn retired_jobs_do_not_interrupt_a_check_or_start_audio() {
        for old in [
            "inventory_drop",
            "battery_drop",
            "live_drop",
            "equipment_drop",
            "practice_forget",
            "editor_drop",
            "voice_offer_drop",
        ] {
            assert!(sound_compatible(old));
        }
        for command in [
            "voice_start",
            "voice_begin",
            "battery_prepare",
            "editor_send",
            "peer_preview",
            "practice_start",
            "cable_start",
            "speaker",
            "unknown",
        ] {
            assert!(!sound_compatible(command));
        }
    }

    #[test]
    fn a_preview_never_claims_the_active_control_path_and_defaults_wait_for_idle() {
        for (cmd, operation, kind) in [
            ("workflow_preview", "", LocalSettings::Example),
            ("dictionary_sample", "", LocalSettings::Example),
            ("dictionary_review", "", LocalSettings::DictionaryReview),
            ("dictionary_save", "", LocalSettings::DictionarySave),
            ("workflow_default", "", LocalSettings::Workflow),
            ("hotwords_preview", "", LocalSettings::Hotwords),
            ("voice_offer", "", LocalSettings::VoiceOffer),
            ("prompt_sample", "", LocalSettings::Prompt),
            ("prompt_preview", "", LocalSettings::Prompt),
            ("prompt_apply", "", LocalSettings::Prompt),
            ("prompt_save", "", LocalSettings::PromptWrite),
            ("history_open", "", LocalSettings::History),
            ("history_search", "", LocalSettings::History),
            ("history_save_review", "", LocalSettings::History),
            ("history_detail", "", LocalSettings::History),
            ("history_review", "", LocalSettings::History),
            ("history_apply", "", LocalSettings::History),
            ("restore_choose", "", LocalSettings::BackupRead),
            ("restore_preview", "", LocalSettings::BackupRead),
            ("restore_page", "", LocalSettings::BackupRead),
            ("restore_review", "", LocalSettings::BackupRead),
            ("backup_export", "", LocalSettings::BackupRead),
            ("restore_apply", "", LocalSettings::BackupWrite),
            ("equipment_prepare", "", LocalSettings::Equipment),
            ("equipment_check", "", LocalSettings::Equipment),
            ("recognizer_point", "restore", LocalSettings::Restore),
            ("recognizer_point", "remember", LocalSettings::Remember),
            ("recognizer_point", "forget", LocalSettings::Remember),
        ] {
            assert_eq!(
                LocalSettings::parse(cmd, &json!({"operation":operation})),
                Some(kind)
            );
            for busy in [false, true] {
                for watching in [false, true] {
                    assert!(kind.admit(true, busy, watching).is_err());
                    let result = kind.admit(false, busy, watching);
                    let active_ok = matches!(
                        kind,
                        LocalSettings::Example | LocalSettings::DictionaryReview
                    ) || !busy
                        && (!watching
                            || matches!(
                                kind,
                                LocalSettings::Equipment
                                    | LocalSettings::Remember
                                    | LocalSettings::Hotwords
                                    | LocalSettings::Prompt
                                    | LocalSettings::History
                                    | LocalSettings::VoiceOffer
                                    | LocalSettings::BackupRead
                            ));
                    assert_eq!(result.is_ok(), active_ok);
                }
            }
        }
        for other in ["voice_start", "rewrite", "save", "task_confirm", "unknown"] {
            assert!(LocalSettings::parse(other, &Value::Null).is_none());
        }
    }
}
