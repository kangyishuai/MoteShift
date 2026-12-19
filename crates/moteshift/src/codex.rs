//! Minimal, explicitly invoked Codex proxy adapter. No user prompt is passed
//! via process arguments. No automatic resume, creation, approval or retry.
mod turn;
use crate::{
    storage::{Result, Store},
    tasks::{Binding, Task, digest, thread_id},
};
use moteshift_core::agent::Evidence;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
        mpsc,
    },
    time::Duration,
    time::Instant,
};
pub use turn::{Turn, read_turn};

const FAILURE: &str = "未能确认 Codex 代理，请核对本机运行实例和协议版本";
const UNKNOWN: &str = "回执未知，请在原宿主核对。不会自动重试。";

/// Resolved by desktop bundle location or an explicitly configured absolute CLI path.
/// Never perform PATH lookup in an untrusted workspace.
pub fn executable() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let choices = [
        "/Applications/ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex",
        "/Applications/Codex.app/Contents/Resources/codex",
        "/opt/homebrew/bin/codex",
        "/usr/local/bin/codex",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect();
    #[cfg(windows)]
    let choices = std::env::var_os("LOCALAPPDATA")
        .into_iter()
        .map(|local| PathBuf::from(local).join("Programs/Codex/codex.exe"))
        .collect();
    #[cfg(not(any(target_os = "macos", windows)))]
    let choices = Vec::new();
    select_program(
        std::env::var_os("MOTESHIFT_CODEX_BINARY").map(PathBuf::from),
        choices,
    )
}

fn select_program(override_path: Option<PathBuf>, choices: Vec<PathBuf>) -> Option<PathBuf> {
    let paths = match override_path {
        Some(only) => vec![only],
        None => choices,
    };
    let name = if cfg!(windows) { "codex.exe" } else { "codex" };
    paths.into_iter().find(|p| {
        p.is_absolute()
            && !p.as_os_str().to_string_lossy().starts_with(r"\\")
            && !p.as_os_str().to_string_lossy().starts_with("//")
            && p.file_name()
                .is_some_and(|s| s.eq_ignore_ascii_case(std::ffi::OsStr::new(name)))
            && p.is_file()
    })
}

/// One transient CLI identity. No path or file handle is serialized.
#[derive(Clone, PartialEq, Eq)]
pub struct Program {
    path: PathBuf,
    resolved: PathBuf,
    file: Arc<same_file::Handle>,
    bytes: u64,
    modified: std::time::SystemTime,
}
impl Program {
    fn current() -> Result<Self> {
        Self::read(executable().ok_or("找不到指定的 Codex CLI，请检查安装路径")?)
    }
    fn read(path: PathBuf) -> Result<Self> {
        let resolved = std::fs::canonicalize(&path).map_err(|_| FAILURE)?;
        let file = std::fs::File::open(&resolved).map_err(|_| FAILURE)?;
        let meta = file.metadata().map_err(|_| FAILURE)?;
        if !meta.is_file() {
            return Err(FAILURE);
        }
        Ok(Self {
            path,
            resolved,
            file: Arc::new(same_file::Handle::from_file(file).map_err(|_| FAILURE)?),
            bytes: meta.len(),
            modified: meta.modified().map_err(|_| FAILURE)?,
        })
    }
    fn revalidate(&self) -> Result<()> {
        if &Self::current()? != self {
            return Err("Codex 程序已发生变化，请重新检查会话");
        }
        Ok(())
    }
}

struct Proxy {
    process: Child,
    closing: Arc<std::sync::atomic::AtomicBool>,
    writer: mpsc::SyncSender<Frame>,
    gate: Gate,
    end: Instant,
    messages: mpsc::Receiver<Result<Value>>,
}

impl Drop for Proxy {
    fn drop(&mut self) {
        // This is our own short-lived proxy process. It is not the agent or daemon.
        self.closing.store(true, Ordering::Release);
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}
fn pump(
    stdout: impl Read,
    tx: mpsc::SyncSender<Result<Value>>,
    gate: Gate,
    closing: Arc<std::sync::atomic::AtomicBool>,
) {
    struct Close(Gate, Arc<std::sync::atomic::AtomicBool>);
    impl Drop for Close {
        fn drop(&mut self) {
            if !self.1.load(Ordering::Acquire) {
                self.0.cancel();
            }
        }
    }
    let guard = Close(gate, closing);
    let mut input = BufReader::new(stdout);
    for _ in 0..64 {
        let mut line = Vec::new();
        if input
            .by_ref()
            .take(1_048_577)
            .read_until(b'\n', &mut line)
            .is_err()
            || line.len() > 1_048_576
            || !line.ends_with(b"\n")
        {
            return;
        }
        let Some(message) = crate::response::parse(&line) else {
            return;
        };
        // No server-initiated request can receive a fabricated approval.
        if message.get("method").is_some() {
            if message.get("id").is_some() {
                guard.0.cancel();
                let _ = tx.try_send(Err(FAILURE));
                return;
            }
            continue;
        }
        if tx.try_send(Ok(message)).is_err() {
            return;
        }
    }
}

const CANCELLED: &str = "已停止，尚未交给助手";
const WAIT: u8 = 0;
const SENT: u8 = 1;
const VOID: u8 = 2;
/// One-shot send authority. The pipe writer and the foreground cancellation
/// handler compete for the same token. At most one of them can win.
#[derive(Clone)]
pub struct Gate {
    phase: Arc<AtomicU8>,
    no_follow_up: Arc<std::sync::atomic::AtomicBool>,
    expires: Instant,
}
impl Gate {
    /// Deadline starts at preview, not at the end of the handshake.
    pub fn until(expires: Instant) -> Self {
        Self {
            phase: Arc::new(AtomicU8::new(WAIT)),
            no_follow_up: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            expires,
        }
    }
    /// False means the transport may have received the request.
    pub fn cancel(&self) -> bool {
        self.no_follow_up.store(true, Ordering::Release);
        self.phase
            .compare_exchange(WAIT, VOID, Ordering::AcqRel, Ordering::Acquire)
            != Err(SENT)
    }
    /// Absolute expiry for the observation. UI delivery never renews it.
    pub fn deadline(&self) -> Instant {
        self.expires
    }
    /// True only before revocation, timeout or use.
    pub fn valid(&self) -> bool {
        self.phase.load(Ordering::Acquire) == WAIT && Instant::now() < self.expires
    }
    fn check(&self) -> Result<()> {
        if self.phase.load(Ordering::Acquire) == VOID || Instant::now() >= self.expires {
            Err(CANCELLED)
        } else {
            Ok(())
        }
    }
    // An issued change can still require a readback. Revocation cannot
    // recall the first request, but must stop all subsequent reads.
    pub(crate) fn has_time(&self, required: Duration) -> bool {
        self.valid() && self.expires.saturating_duration_since(Instant::now()) > required
    }
    pub(crate) fn can_read(&self) -> bool {
        !self.no_follow_up.load(Ordering::Acquire) && self.check().is_ok()
    }
    pub(crate) fn claim(&self) -> Result<()> {
        self.claim_before(self.expires)
    }
    fn claim_before(&self, deadline: Instant) -> Result<()> {
        self.check()?;
        if Instant::now() >= deadline || self.no_follow_up.load(Ordering::Acquire) {
            return Err(CANCELLED);
        }
        self.phase
            .compare_exchange(WAIT, SENT, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| CANCELLED)?;
        Ok(())
    }
}

struct Frame {
    bytes: Vec<u8>,
    gate: Gate,
    effect: bool,
    deadline: Instant,
    done: mpsc::Sender<Result<()>>,
}

fn write_pipe(mut input: impl Write, rx: mpsc::Receiver<Frame>) {
    for frame in rx {
        let result = (|| {
            if frame.effect {
                frame.gate.claim_before(frame.deadline)?;
            } else if Instant::now() >= frame.deadline || !frame.gate.can_read() {
                return Err(CANCELLED);
            }
            input
                .write_all(&frame.bytes)
                .and_then(|_| input.flush())
                .map_err(|_| FAILURE)
        })();
        if frame.done.send(result).is_err() || result.is_err() {
            return;
        }
    }
}

trait Rpc {
    fn request(&mut self, id: u32, method: &str, params: Value) -> Result<Value>;
    fn ready(&mut self) -> Result<()>;
}

impl Proxy {
    fn connect(gate: &Gate) -> Result<Self> {
        gate.check()?;
        Self::connect_program(gate, &Program::current()?)
    }
    fn connect_program(gate: &Gate, program: &Program) -> Result<Self> {
        gate.check()?;
        program.revalidate()?;
        let mut command = Command::new(&program.resolved);
        command
            .args(["app-server", "proxy"])
            .current_dir(std::env::temp_dir())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let process = command.spawn().map_err(|_| FAILURE)?;
        let proxy = Self::supervise(process, gate, Duration::from_secs(15))?;
        program.revalidate()?;
        gate.check()?;
        Ok(proxy)
    }
    fn supervise(process: Child, gate: &Gate, budget: Duration) -> Result<Self> {
        // This owner never blocks on a pipe. Dropping it on timeout also
        // closes a child that has stopped reading its standard input.
        let (tx, messages) = mpsc::sync_channel(2);
        let (writer, rx) = mpsc::sync_channel(1);
        let closing = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut owner = Self {
            closing: closing.clone(),
            process,
            writer,
            messages,
            gate: gate.clone(),
            end: Instant::now() + budget,
        };
        let stdout = owner.process.stdout.take().ok_or(FAILURE)?;
        let stdin = owner.process.stdin.take().ok_or(FAILURE)?;
        let active = gate.clone();
        std::thread::Builder::new()
            .spawn(move || pump(stdout, tx, active, closing))
            .map_err(|_| FAILURE)?;
        std::thread::Builder::new()
            .spawn(move || write_pipe(stdin, rx))
            .map_err(|_| FAILURE)?;
        Ok(owner)
    }
    fn wait<T>(&self, rx: &mpsc::Receiver<Result<T>>, deadline: Instant) -> Result<T> {
        loop {
            if self.gate.phase.load(Ordering::Acquire) == VOID {
                return Err(CANCELLED);
            }
            let left = deadline
                .checked_duration_since(Instant::now())
                .ok_or(FAILURE)?;
            match rx.recv_timeout(left.min(Duration::from_millis(40))) {
                Ok(result) => return result,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => return Err(FAILURE),
            }
        }
    }
    fn send(&self, message: Value, effect: bool, deadline: Instant) -> Result<()> {
        self.gate.check()?;
        let (done, rx) = mpsc::channel();
        let mut bytes = serde_json::to_vec(&message).map_err(|_| FAILURE)?;
        bytes.push(b'\n');
        self.writer
            .try_send(Frame {
                bytes,
                gate: self.gate.clone(),
                effect,
                deadline,
                done,
            })
            .map_err(|_| FAILURE)?;
        self.wait(&rx, deadline)
    }
}
impl Rpc for Proxy {
    fn request(&mut self, id: u32, method: &str, params: Value) -> Result<Value> {
        let deadline = self.end.min(Instant::now() + Duration::from_secs(7));
        // Unknown or admission-only controls must not travel as reads.
        let effect = match method {
            "initialize" | "thread/read" | "thread/turns/list" | "thread/queue/list" => false,
            "thread/queue/add" => true,
            _ => return Err(FAILURE),
        };
        self.send(
            json!({"id":id,"method":method,"params":params}),
            effect,
            deadline,
        )?;
        let reply = self.wait(&self.messages, deadline)?;
        if reply["id"] != id || reply.get("error").is_some() {
            return Err(FAILURE);
        }
        reply.get("result").cloned().ok_or(FAILURE)
    }
    fn ready(&mut self) -> Result<()> {
        self.send(json!({"method":"initialized","params":{}}), false, self.end)
    }
}

fn nonempty(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|x| !x.trim().is_empty() && x.len() <= 1024 && !x.chars().any(char::is_control))
        .ok_or(FAILURE)
}

// Some protocol versions omit this redundant identifier. If provided,
// the enclosing request must agree with it at every attribution boundary.
fn check_owner(value: &Value, task: &Task) -> Result<()> {
    if !value.is_object()
        || value
            .get("threadId")
            .is_some_and(|id| *id != task.entry.reference)
    {
        return Err(UNKNOWN);
    }
    Ok(())
}

fn metadata(link: &mut impl Rpc, task: &Task, expected: Option<&str>) -> Result<(String, Value)> {
    let reference = thread_id(&task.entry.reference)?;
    if task.entry.provider != "codex"
        || task.entry.instance != "local"
        || reference != task.entry.reference
    {
        return Err(FAILURE);
    }
    let init=link.request(1,"initialize",json!({
        "clientInfo":{"name":"moteshift","title":"MoteShift","version":env!("CARGO_PKG_VERSION")},
        "capabilities":{"experimentalApi":true}
    }))?;
    let agent = nonempty(&init["userAgent"])?;
    let home = nonempty(&init["codexHome"])?;
    if !(agent.to_lowercase().contains("codex") || agent.starts_with("moteshift/"))
        || !std::path::Path::new(home).is_absolute()
        || init["platformOs"] != std::env::consts::OS
        || init["platformFamily"] != std::env::consts::FAMILY
    {
        return Err(FAILURE);
    }
    let scope = digest(&format!("codex\0{home}\0{reference}"));
    if expected.is_some_and(|old| old != scope) {
        return Err("宿主实例已改变，未读取会话");
    }
    link.ready()?;
    let mut snapshot = link.request(
        2,
        "thread/read",
        json!({"threadId":reference,"includeTurns":false}),
    )?;
    check_owner(&snapshot, task).map_err(|_| FAILURE)?;
    let thread = snapshot.get_mut("thread").ok_or(FAILURE)?.take();
    check_owner(&thread, task).map_err(|_| FAILURE)?;
    if thread["id"] != reference {
        return Err("会话不匹配，停止操作");
    }
    Ok((scope, thread))
}

/// One inspected local host/session and the directory it reported.
/// The directory stays in memory for the preview, never in the journal.
#[derive(Clone, PartialEq, Eq)]
pub struct QueueTarget {
    /// Full durable instance/session fingerprint. Never route on a short hint.
    pub scope: String,
    /// The exact native absolute path displayed for this attempt only.
    pub directory: String,
    /// Only a live inspection carries authority to open a second proxy.
    pub program: Option<Program>,
}

fn directory(value: &Value) -> Result<&str> {
    let missing = "无法核对会话工作目录，请回原助手检查";
    let s = nonempty(value).map_err(|_| missing)?;
    if s.trim()!=s||s.chars().any(|c|matches!(c,'\u{ad}'|'\u{61c}'|'\u{180e}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'|'\u{fffd}')){
        return Err(missing);
    }
    let path = std::path::Path::new(s);
    if !path.is_absolute()
        || s.starts_with("//")
        || s.starts_with(r"\\")
        || s.split(std::path::is_separator)
            .any(|part| matches!(part, "." | "..") || part.trim() != part)
    {
        return Err(missing);
    }
    #[cfg(windows)]
    if !matches!(path.components().next(),Some(std::path::Component::Prefix(v)) if matches!(v.kind(),std::path::Prefix::Disk(_)))
    {
        return Err(missing);
    }
    Ok(s)
}

fn verify(link: &mut impl Rpc, task: &Task, expected: Option<&str>) -> Result<QueueTarget> {
    let (scope, thread) = metadata(link, task, expected)?;
    if thread["canAcceptDirectInput"] != true || thread["status"]["type"] != "active" {
        return Err("仅允许给正在运行的会话排队。空闲或未加载时请回原会话。");
    }
    if !thread["status"]["activeFlags"]
        .as_array()
        .is_some_and(Vec::is_empty)
    {
        return Err("无法排除待答或审批，请回原会话处理");
    }
    // This is an exact comparison of reported strings. Never resolve, read
    // or open a host-provided path on behalf of the user.
    Ok(QueueTarget {
        scope,
        directory: directory(&thread["cwd"])?.to_owned(),
        program: None,
    })
}

/// A read-only, point-in-time observation. No capabilities or message bodies.
/// In particular, "idle" is not a terminal receipt for a previous operation.
#[derive(Debug, serde::Serialize)]
pub struct Runtime {
    state: &'static str,
    fingerprint: String,
    pinned: bool,
}

fn runtime(
    link: &mut impl Rpc,
    task: &Task,
    expected: Option<&str>,
    gate: &Gate,
) -> Result<Runtime> {
    gate.check()?;
    let (scope, thread) = metadata(link, task, expected)?;
    gate.check()?;
    let status = &thread["status"];
    let flags = status.get("activeFlags");
    let state = match status["type"].as_str() {
        Some("active") => match flags.and_then(Value::as_array).map(Vec::as_slice) {
            Some([]) => "running",
            Some([a]) if a == "waitingOnUserInput" => "question",
            Some([a]) if a == "waitingOnApproval" => "approval",
            Some([a, b])
                if (a == "waitingOnApproval" && b == "waitingOnUserInput")
                    || (b == "waitingOnApproval" && a == "waitingOnUserInput") =>
            {
                "both"
            }
            _ => "unknown",
        },
        Some("notLoaded") if flags.is_none() => "unloaded",
        Some("idle") if flags.is_none() => "idle",
        Some("systemError") if flags.is_none() => "error",
        _ => "unknown",
    };
    Ok(Runtime {
        state,
        fingerprint: scope.get(..12).ok_or(FAILURE)?.into(),
        pinned: expected.is_some(),
    })
}

/// Read exactly one explicitly approved local Codex thread. No resume, prompt,
/// turn history, queue query, subscription, binding change or journal update.
pub fn read_status(store: &Store, task: &Task, gate: &Gate) -> Result<Runtime> {
    let expected = store.task_scope(task)?;
    let mut link = Proxy::connect(gate)?;
    let result = runtime(&mut link, task, expected.as_deref(), gate)?;
    if store.task_scope(task)? != expected {
        return Err(FAILURE);
    }
    Ok(result)
}

fn post(
    link: &mut impl Rpc,
    db: &mut Store,
    task: &Task,
    config: u64,
    text: &str,
    gate: &Gate,
    expected: &QueueTarget,
) -> Result<()> {
    if !task.can_queue() || text.trim().is_empty() || text.len() > 16384 || text.contains('\0') {
        return Err("请检查会话和草稿");
    }
    gate.check()?;
    let (current, settings) = db.settings()?;
    if config != current || settings.boundary != crate::config::Boundary::Cloud {
        return Err("请核对处理范围");
    }
    let actual = verify(link, task, Some(&expected.scope))?;
    if actual.scope != expected.scope || actual.directory != expected.directory {
        return Err("宿主实例或会话工作目录已改变，未发出草稿");
    }
    gate.check()?;
    let b = db.reserve_queue(task, config, actual.scope)?;
    let ack = link.request(
        3,
        "thread/queue/add",
        json!({"threadId":task.entry.reference,
        "clientUserMessageId":b.ticket,"input":[{"type":"text","text":text}]}),
    );
    if gate.cancel() {
        // Only if our pipe writer provably never took the frame. No host
        // claim, timeout, local button or later connection can assert this.
        db.abandon_codex(task, &b)?;
        return Err(CANCELLED);
    }
    let response = ack.map_err(|_| UNKNOWN)?;
    check_owner(&response, task)?;
    let item = &response["queuedSubmission"];
    check_owner(item, task)?;
    check_owner(&item["input"][0], task)?;
    if item["clientUserMessageId"] != b.ticket
        || !item["input"]
            .as_array()
            .is_some_and(|a| a.len() == 1 && a[0]["type"] == "text" && a[0]["text"] == text)
    {
        return Err(UNKNOWN);
    }
    let receipt = digest(nonempty(&item["id"]).map_err(|_| UNKNOWN)?);
    db.accept(&b, Evidence::Queued, Some(&receipt))
}

/// Explicit user-requested identity probe. No prompt, no turns, no resume.
pub fn inspect_local(task: &Task, gate: &Gate, pinned: Option<&str>) -> Result<QueueTarget> {
    if !task.can_queue() {
        return Err(FAILURE);
    }
    gate.check()?;
    let program = Program::current()?;
    let mut scope = verify(&mut Proxy::connect_program(gate, &program)?, task, pinned)?;
    gate.check()?;
    scope.program = Some(program);
    Ok(scope)
}

/// Add only to a running, exactly matched task. Never create, steer, wake,
/// respond to an approval, pass a prompt in argv, or resend on failure.
pub fn queue_local(
    db: &mut Store,
    task: &Task,
    config: u64,
    text: &str,
    gate: &Gate,
    expected: &QueueTarget,
) -> Result<()> {
    let program = expected.program.as_ref().ok_or(FAILURE)?;
    post(
        &mut Proxy::connect_program(gate, program)?,
        db,
        task,
        config,
        text,
        gate,
        expected,
    )
}

fn proof(link: &mut impl Rpc, task: &Task, b: &Binding, gate: &Gate) -> Result<()> {
    if metadata(link, task, Some(&b.scope))?.0 != b.scope {
        return Err(UNKNOWN);
    }
    let mut matches = 0;
    let mut cursor = Value::Null;
    let mut complete = false;
    let mut seen = std::collections::BTreeSet::new();
    let mut cursors = std::collections::BTreeSet::new();
    for page in 0..8 {
        gate.check()?;
        let turns=link.request(3+page,"thread/turns/list",json!({
            "threadId":task.entry.reference,"limit":12,"cursor":cursor,"sortDirection":"desc","itemsView":"summary","deferImages":true
        }))?;
        check_owner(&turns, task)?;
        let data = turns["data"]
            .as_array()
            .filter(|a| a.len() <= 12)
            .ok_or(UNKNOWN)?;
        for turn in data {
            check_owner(turn, task)?;
            let id = nonempty(&turn["id"])?;
            if !seen.insert(id.to_string())
                || !matches!(turn["itemsView"].as_str(), Some("summary" | "full"))
            {
                return Err(UNKNOWN);
            }
            for item in turn["items"].as_array().ok_or(UNKNOWN)? {
                if item["type"] == "userMessage" && item["clientId"] == b.ticket {
                    check_owner(item, task)?;
                    if item.get("turnId").is_some_and(|v| v != id) {
                        return Err(UNKNOWN);
                    }
                    nonempty(&item["id"])?;
                    if !matches!(
                        turn["status"].as_str(),
                        Some("completed" | "failed" | "interrupted")
                    ) || !matches!((turn["startedAt"].as_i64(),turn["completedAt"].as_i64()),(Some(start),Some(end)) if start>0 && start<=end)
                    {
                        return Err("原轮次还没结束，保留待核对");
                    }
                    matches += 1;
                }
            }
        }
        cursor = turns.get("nextCursor").cloned().ok_or(UNKNOWN)?;
        if cursor.is_null() {
            complete = true;
            break;
        }
        if !cursors.insert(nonempty(&cursor)?.to_owned()) {
            return Err(UNKNOWN);
        }
    }
    if !complete || matches != 1 {
        return Err(UNKNOWN);
    }
    cursor = Value::Null;
    cursors.clear();
    seen.clear();
    for page in 0..4 {
        gate.check()?;
        let queue = link.request(
            11 + page,
            "thread/queue/list",
            json!({"threadId":task.entry.reference,"cursor":cursor,"limit":64}),
        )?;
        check_owner(&queue, task)?;
        for row in queue["data"]
            .as_array()
            .filter(|a| a.len() <= 64)
            .ok_or(UNKNOWN)?
        {
            check_owner(row, task)?;
            let row_id = nonempty(&row["id"])?;
            if !seen.insert(row_id.to_owned())
                || nonempty(&row["clientUserMessageId"])? == b.ticket
                || b.receipt.as_ref() == Some(&digest(row_id))
            {
                return Err(UNKNOWN);
            }
        }
        cursor = queue.get("nextCursor").cloned().ok_or(UNKNOWN)?;
        if cursor.is_null() {
            return gate.check();
        }
        if !cursors.insert(nonempty(&cursor)?.to_owned()) {
            return Err(UNKNOWN);
        }
    }
    Err(UNKNOWN)
}

/// One pending operation captured when the user previews a receipt check.
/// The host ticket, instance and any acknowledgement stay off the UI.
pub struct Receipt {
    binding: Binding,
    config: u64,
}
impl Receipt {
    /// Match the operation selected in the task list, without contacting the host.
    pub fn preview(db: &Store, task: &Task, config: u64, selected: &str) -> Result<Self> {
        let value = Self {
            binding: db.binding(task)?,
            config,
        };
        value.validate(db, task, selected)?;
        Ok(value)
    }
    /// Stable local number, represented as a decimal string in the WebView.
    pub fn number(&self) -> String {
        self.binding.op.serial.to_string()
    }

    /// No authority carries over to the next action in the same conversation.
    pub fn validate(&self, db: &Store, task: &Task, selected: &str) -> Result<()> {
        let current = db.binding(task)?;
        if selected != self.number()
            || current.op != self.binding.op
            || current.scope != self.binding.scope
            || current.ticket != self.binding.ticket
            || current.receipt != self.binding.receipt
            || db.settings()?.0 != self.config
            || db.task_scope(task)?.as_deref() != Some(self.binding.scope.as_str())
        {
            return Err("原操作或回执已变化，请重新核对");
        }
        Ok(())
    }

    fn recheck<T: Rpc>(
        &self,
        db: &mut Store,
        task: &Task,
        gate: &Gate,
        open: impl FnOnce() -> Result<T>,
    ) -> Result<()> {
        gate.check()?;
        let serial = self.number();
        self.validate(db, task, &serial)?;
        let mut link = open()?;
        gate.check()?;
        self.validate(db, task, &serial)?;
        proof(&mut link, task, &self.binding, gate)?;
        self.validate(db, task, &serial)?;
        gate.claim()?;
        db.accept(&self.binding, Evidence::Terminal, None)
    }
    /// Check exactly the previewed operation against the local proxy.
    /// A unique terminal turn and no queued copy are both required.
    pub fn recheck_local(&self, db: &mut Store, task: &Task, gate: &Gate) -> Result<()> {
        self.recheck(db, task, gate, || Proxy::connect(gate))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{storage::local_ref, tasks::Entry};
    type Test = std::result::Result<(), Box<dyn std::error::Error>>;
    const A: &str = "11111111-1111-4111-8111-111111111111";
    const B: &str = "22222222-2222-4222-8222-222222222222";
    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn sample(id: &str, status: &str) -> Entry {
        Entry {
            provider: "codex".into(),
            reference: id.into(),
            title: "同名测试".into(),
            state: status.into(),
            instance: "local".into(),
            project: "测试".into(),
        }
    }
    fn setup() -> Result<(Temp, Store, Task)> {
        let tmp = Temp(std::env::temp_dir().join(format!("mote-inbox-{}", local_ref()?)));
        let mut store = Store::open(&tmp.0)?;
        let (v, mut pref) = store.settings()?;
        pref.boundary = crate::config::Boundary::Cloud;
        store.save(v, &pref)?;
        let id = store.bind_task(sample(A, "running"), 1)?;
        let task = store.task(&id, 1)?;
        Ok((tmp, store, task))
    }
    fn mock_dir() -> String {
        if cfg!(windows) {
            r"C:\Synthetic\Example One".into()
        } else {
            "/synthetic/Example One".into()
        }
    }
    struct Mock {
        init: Value,
        thread: Value,
        gate: Gate,
        cancel: bool,
        received: u32,
        reads: usize,
        ack: bool,
        foreign: bool,
        queue: Value,
        turns: Value,
    }
    impl Mock {
        fn new() -> Self {
            Self {
                init: json!({"userAgent":"codex/0.1","codexHome":std::env::temp_dir(),
                    "platformFamily":std::env::consts::FAMILY,"platformOs":std::env::consts::OS}),
                thread: json!({"id":A,"cwd":mock_dir(),"canAcceptDirectInput":true,"status":{"type":"active","activeFlags":[]}}),
                gate: Gate::until(Instant::now() + Duration::from_secs(60)),
                cancel: false,
                received: 0,
                reads: 0,
                ack: true,
                foreign: false,
                queue: json!({"data":[],"nextCursor":null}),
                turns: json!({"data":[]}),
            }
        }
        fn run(&mut self, db: &mut Store, t: &Task) -> Result<()> {
            let scope = digest(&format!("codex\0{}\0{A}", std::env::temp_dir().display()));
            post(
                self,
                db,
                t,
                2,
                "sample",
                &self.gate.clone(),
                &QueueTarget {
                    scope,
                    directory: mock_dir(),
                    program: None,
                },
            )
        }
    }
    impl Rpc for Mock {
        fn ready(&mut self) -> Result<()> {
            Ok(())
        }
        fn request(&mut self, id: u32, method: &str, params: Value) -> Result<Value> {
            if id != 1 {
                assert_eq!(params["threadId"], A);
            }
            match (id, method) {
                (1, "initialize") => Ok(self.init.clone()),
                (2, "thread/read") => {
                    self.reads += 1;
                    assert_eq!(params, json!({"threadId":A,"includeTurns":false}));
                    assert_eq!(params["includeTurns"], false);
                    Ok(json!({"thread":self.thread}))
                }
                (3, "thread/queue/add") => {
                    assert_eq!(params["input"][0]["text"], "sample");
                    if self.cancel {
                        assert!(self.gate.cancel());
                    }
                    self.gate.claim()?;
                    self.received += 1;
                    assert!(!self.gate.cancel());
                    let ticket = if self.ack {
                        params["clientUserMessageId"].clone()
                    } else {
                        json!("wrong")
                    };
                    Ok(
                        json!({"queuedSubmission":{"id":"response","threadId":if self.foreign {B}else{A},"clientUserMessageId":ticket,"input":params["input"]}}),
                    )
                }
                (3, "thread/turns/list") => Ok(self.turns.clone()),
                (4, "thread/turns/list") => Ok(self.turns["more"].clone()),
                (11, "thread/queue/list") => Ok(self.queue.clone()),
                (12, "thread/queue/list") => Ok(self.queue["more"].clone()),
                _ => Err(FAILURE),
            }
        }
    }

    #[test]
    fn a_runtime_snapshot_never_turns_into_an_operation_or_an_ack() -> Test {
        let (_tmp, mut store, t) = setup()?;
        let mut host = Mock::new();
        let gate = host.gate.clone();
        assert_eq!(store.task_scope(&t)?, None);
        assert!(runtime(&mut host, &t, Some("another-home"), &gate).is_err());
        assert_eq!(host.reads, 0);
        let scope = digest(&format!("codex\0{}\0{A}", std::env::temp_dir().display()));
        let op = store
            .reserve_queue(&t, store.settings()?.0, scope.clone())?
            .op;
        assert_eq!(store.task_scope(&t)?, Some(scope.clone()));
        host.thread["preview"] = json!("private-sample");
        host.thread["name"] = json!("private-sample");
        host.thread["modelProvider"] = json!("private-sample");
        host.thread["path"] = json!("private-sample");
        for (status, label) in [
            (json!({"type":"idle"}), "idle"),
            (json!({"type":"notLoaded"}), "unloaded"),
            (json!({"type":"systemError"}), "error"),
            (json!({"type":"active","activeFlags":[]}), "running"),
            (
                json!({"type":"active","activeFlags":["waitingOnApproval"]}),
                "approval",
            ),
            (
                json!({"type":"active","activeFlags":["waitingOnUserInput"]}),
                "question",
            ),
            (
                json!({"type":"active","activeFlags":["waitingOnUserInput","waitingOnApproval"]}),
                "both",
            ),
            (
                json!({"type":"idle","activeFlags":["waitingOnApproval"]}),
                "unknown",
            ),
            (json!({"type":"active","activeFlags":["future"]}), "unknown"),
            (json!({"type":"active"}), "unknown"),
            (json!({"type":"done"}), "unknown"),
        ] {
            host.thread["status"] = status;
            let result = runtime(&mut host, &t, Some(&scope), &gate)?;
            assert!(result.pinned);
            assert_eq!(result.state, label);
            assert!(!serde_json::to_string(&result)?.contains("private-sample"));
            assert!(store.journal()?.blocked(t.target()?));
            assert_eq!(store.binding(&t)?.op, op);
        }
        assert_eq!(host.reads, 11);
        assert_eq!(host.received, 0);
        host.thread["id"] = json!("other");
        assert!(runtime(&mut host, &t, None, &gate).is_err());
        gate.cancel();
        assert!(runtime(&mut host, &t, None, &gate).is_err());
        assert_eq!(host.reads, 12);
        Ok(())
    }

    #[test]
    fn stale_labels_and_reordered_lists_never_retarget() -> Test {
        let (_tmp, mut db, t) = setup()?;
        assert!(
            db.bind_task(sample(&format!("codex://threads/{A}"), "idle"), 2)
                .is_err()
        );
        let other = db.bind_task(sample(B, "approval"), 2)?;
        assert_eq!(db.tasks()?[0].id, other);
        for n in 0..100 {
            assert_eq!(db.task(&t.id, 1)?.entry.reference, A);
            assert!(!db.task(&other, n + 1)?.can_queue());
            db.mark_task(
                &other,
                n + 1,
                if n % 2 == 0 { "question" } else { "approval" },
                n + 3,
            )?;
        }
        db.mark_task(&t.id, 1, "approval", 999)?;
        assert!(Mock::new().run(&mut db, &t).is_err());
        assert!(db.unbind_task(&t.id, 1).is_err());
        let original = t.target()?;
        db.unbind_task(&t.id, 2)?;
        let replacement = db.bind_task(sample(A, "running"), 1000)?;
        assert_ne!(replacement, t.id);
        assert_eq!(db.task(&replacement, 1)?.target()?, original);
        Ok(())
    }

    #[test]
    fn explicit_cli_never_falls_back_and_replacement_changes_identity() -> Test {
        let (tmp, _store, _task) = setup()?;
        let name = if cfg!(windows) { "codex.exe" } else { "codex" };
        let fallback = tmp.0.join(name);
        std::fs::write(&fallback, b"synthetic file only")?;
        let bad = tmp.0.join("missing").join(name);
        assert_eq!(
            select_program(None, vec![fallback.clone()]),
            Some(fallback.clone())
        );
        for entry in [bad, PathBuf::from(name), PathBuf::new(), tmp.0.clone()] {
            assert!(select_program(Some(entry), vec![fallback.clone()]).is_none());
        }
        let program = Program::read(fallback.clone())?;
        assert!(program == Program::read(fallback.clone())?);
        std::fs::rename(&fallback, tmp.0.join("old"))?;
        std::fs::write(&fallback, b"synthetic file only")?;
        assert!(program != Program::read(fallback.clone())?);
        drop(program);
        Ok(())
    }

    #[test]
    fn a_receipt_preview_never_follows_a_new_operation_in_the_same_task() -> Test {
        let (tmp, mut app, task) = setup()?;
        let mut writer = Store::open(&tmp.0)?;
        let scope = digest(&format!("codex\0{}\0{A}", std::env::temp_dir().display()));
        let first = writer.reserve_queue(&task, 2, scope.clone())?;
        let id = first.op.serial.to_string();
        assert!(Receipt::preview(&app, &task, 2, "0").is_err());
        let review = Receipt::preview(&app, &task, 2, &id)?;
        assert_eq!(review.number(), id);
        assert!(review.validate(&app, &task, "stale").is_err());
        writer.accept(&first, Evidence::Terminal, None)?;
        let second = writer.reserve_queue(&task, 2, scope)?;
        assert_ne!(first.op, second.op);
        let gate = Gate::until(Instant::now() + Duration::from_secs(30));
        assert!(review.validate(&app, &task, &id).is_err());
        let no_proxy = || -> Result<Mock> { panic!("old preview must not open a new connection") };
        assert!(review.recheck(&mut app, &task, &gate, no_proxy).is_err());
        assert_eq!(app.binding(&task)?.op, second.op);
        assert!(app.journal()?.blocked(task.target()?));
        let next = Receipt::preview(&app, &task, 2, &second.op.serial.to_string())?;
        writer.accept(
            &second,
            Evidence::Queued,
            Some(&digest("synthetic-receipt")),
        )?;
        assert!(next.recheck(&mut app, &task, &gate, no_proxy).is_err());
        assert_eq!(app.binding(&task)?.op, second.op);
        Ok(())
    }

    #[test]
    fn directory_change_or_unclear_identity_has_no_side_effects() -> Test {
        let (_tmp, mut db, t) = setup()?;
        let mut host = Mock::new();
        let reviewed = verify(&mut host, &t, None)?;
        assert_eq!(reviewed.directory, mock_dir());
        assert_eq!(host.received, 0);
        let dir = mock_dir();
        for bad in [
            Value::Null,
            json!(true),
            json!("relative"),
            json!("file:///example"),
            json!(format!("{dir}/another")),
            json!(format!("{dir}/../secret")),
            json!(format!("{dir}/\u{202e}name")),
            json!(format!("{dir}\n")),
            json!(format!("{dir}/\u{200b}shadow")),
            json!("//server/share"),
            json!(r"\\server\share"),
        ] {
            let mut next = Mock::new();
            next.thread["cwd"] = bad;
            let gate = next.gate.clone();
            assert!(post(&mut next, &mut db, &t, 2, "sample", &gate, &reviewed).is_err());
            assert_eq!(next.received, 0);
            assert_eq!(db.journal()?.blocked_count(), 0);
            assert!(db.task_scope(&t)?.is_none());
        }
        host.run(&mut db, &t)?;
        assert_eq!(host.received, 1);
        assert!(db.journal()?.blocked(t.target()?));
        Ok(())
    }

    #[test]
    fn malformed_hosts_idle_approval_and_last_instant_cancellation_fail_closed() -> Test {
        let (_tmp, mut db, t) = setup()?;
        for test in 0..12 {
            let mut host = Mock::new();
            match test {
                0 => host.init = Value::Null,
                1 => host.thread["id"] = json!(B),
                2 => host.thread["status"] = json!({"type":"idle"}),
                3 => host.thread["status"] = json!({"type":"active"}),
                4 => host.thread["status"]["activeFlags"] = json!("wrong"),
                5 => host.thread["canAcceptDirectInput"] = json!(false),
                6 => host.thread["status"]["activeFlags"] = json!(["waitingOnApproval"]),
                7 => host.cancel = true,
                8 => host.gate = Gate::until(Instant::now()),
                9 => host.init["platformOs"] = json!("other"),
                10 => host.init["codexHome"] = json!(std::env::temp_dir().join("other")),
                _ => {
                    host.gate.cancel();
                }
            }
            assert!(host.run(&mut db, &t).is_err());
            assert_eq!(host.received, 0);
            assert_eq!(db.journal()?.blocked_count(), 0);
            assert!(db.task_scope(&t)?.is_none());
        }
        // An older association must outlive a rejected new send.
        let scope = digest(&format!("codex\0{}\0{A}", std::env::temp_dir().display()));
        let bound = db.reserve_queue(&t, 2, scope.clone())?;
        assert!(bound.created);
        db.accept(&bound, Evidence::Terminal, None)?;
        let mut host = Mock::new();
        host.cancel = true;
        assert!(host.run(&mut db, &t).is_err());
        assert_eq!(db.task_scope(&t)?, Some(scope));
        assert_eq!(db.journal()?.blocked_count(), 0);
        Ok(())
    }

    #[test]
    fn conflicting_session_markers_never_accept_a_matching_ticket() -> Test {
        let (tmp, mut db, t) = setup()?;
        let mut host = Mock::new();
        host.foreign = true;
        assert!(host.run(&mut db, &t).is_err());
        let bound = db.binding(&t)?;
        assert!(bound.receipt.is_none());
        let mut reader = Mock::new();
        let g = reader.gate.clone();
        let row = json!({"threadId":A,"id":"round","itemsView":"summary","status":"completed","startedAt":5,"completedAt":20,
            "items":[{"type":"userMessage","id":"entry","threadId":A,"turnId":"round","clientId":bound.ticket}]});
        let history = json!({"threadId":A,"nextCursor":null,"data":[row]});
        let queue = json!({"threadId":A,"nextCursor":null,"data":[{"id":"something","threadId":A,"clientUserMessageId":"another"}]});
        for (is_queue, path) in [
            (false, "/threadId"),
            (false, "/data/0/threadId"),
            (false, "/data/0/items/0/threadId"),
            (false, "/data/0/items/0/turnId"),
            (true, "/threadId"),
            (true, "/data/0/threadId"),
        ] {
            reader.turns = history.clone();
            reader.queue = queue.clone();
            let v = if is_queue {
                &mut reader.queue
            } else {
                &mut reader.turns
            };
            *v.pointer_mut(path).ok_or(FAILURE)? = json!(B);
            assert!(proof(&mut reader, &t, &bound, &g).is_err());
            assert!(Store::open(&tmp.0)?.journal()?.blocked(t.target()?));
        }
        reader.turns = history;
        reader.queue = json!({"threadId":B,"data":[],"nextCursor":null});
        assert!(proof(&mut reader, &t, &bound, &g).is_err());
        assert!(db.journal()?.blocked(t.target()?));
        reader.queue = queue;
        proof(&mut reader, &t, &bound, &g)?;
        assert!(db.journal()?.blocked(t.target()?));
        Ok(())
    }

    #[test]
    fn restart_refuses_string_receipts_and_requires_a_unique_terminal_turn() -> Test {
        for ack in [true, false] {
            let (tmp, mut db, t) = setup()?;
            let mut host = Mock::new();
            host.ack = ack;
            assert_eq!(host.run(&mut db, &t).is_ok(), ack);
            assert_eq!(host.received, 1);
            drop(db);
            let mut db = Store::open(&tmp.0)?;
            let bound = db.binding(&t)?;
            assert_eq!(bound.receipt.is_some(), ack);
            assert!(db.unbind_task(&t.id, 1).is_err());
            assert!(!db.reconcile(bound.op, Evidence::Terminal)?);
            assert!(Mock::new().run(&mut db, &t).is_err());
            assert!(db.journal()?.blocked(t.target()?));
            let mut reader = Mock::new();
            let g = reader.gate.clone();
            assert!(proof(&mut reader, &t, &bound, &g).is_err());
            let turn = json!({"id":"round","itemsView":"summary","startedAt":40,"completedAt":42,"status":"completed",
                "items":[{"type":"userMessage","id":"item","clientId":bound.ticket}]});
            reader.turns = json!({"data":[turn,turn]});
            assert!(proof(&mut reader, &t, &bound, &g).is_err());
            reader.turns = json!({"data":[turn],"nextCursor":null});
            reader.turns["data"][0]["itemsView"] = json!(99);
            assert!(proof(&mut reader, &t, &bound, &g).is_err());
            reader.turns["data"][0]["itemsView"] = json!("full");
            reader.turns["data"][0]["startedAt"] = json!(43);
            assert!(proof(&mut reader, &t, &bound, &g).is_err());
            reader.turns["data"][0]["startedAt"] = json!(40);
            reader.turns["data"][0]["status"] = json!("inProgress");
            assert!(proof(&mut reader, &t, &bound, &g).is_err());
            reader.turns = json!({"data":[turn],"nextCursor":null});
            reader.queue = json!({"data":[{"id":"other","clientUserMessageId":bound.ticket}]});
            assert!(proof(&mut reader, &t, &bound, &g).is_err());
            reader.queue = json!({"data":[]});
            assert!(proof(&mut reader, &t, &bound, &g).is_err());
            reader.queue = json!({"data":[],"nextCursor":"q","more":{"data":[{"id":"response","clientUserMessageId":bound.ticket}],"nextCursor":null}});
            assert!(proof(&mut reader, &t, &bound, &g).is_err());
            reader.queue = json!({"data":[],"nextCursor":null});
            reader.turns = json!({"data":[turn]});
            assert!(proof(&mut reader, &t, &bound, &g).is_err());
            let mut later = turn.clone();
            later["id"] = json!("later");
            reader.turns =
                json!({"data":[turn],"nextCursor":"c","more":{"data":[later],"nextCursor":null}});
            assert!(proof(&mut reader, &t, &bound, &g).is_err());
            reader.turns =
                json!({"data":[],"nextCursor":"c","more":{"data":[turn],"nextCursor":null}});
            proof(&mut reader, &t, &bound, &g)?;
            db.accept(&bound, Evidence::Terminal, None)?;
            assert!(!Store::open(&tmp.0)?.journal()?.blocked(t.target()?));
        }
        Ok(())
    }

    #[test]
    fn broken_schema_is_never_recreated_over_pending_records() -> Test {
        for sql in [
            "DROP TABLE tasks",
            "DELETE FROM queue_links",
            "UPDATE queue_links SET receipt=NULL",
            "UPDATE queue_links SET scope=lower(hex(randomblob(32)))",
            "UPDATE tasks SET reference='bad'",
        ] {
            let (tmp, mut db, t) = setup()?;
            Mock::new().run(&mut db, &t)?;
            drop(db);
            let raw = rusqlite::Connection::open(tmp.0.join("state.sqlite3"))?;
            raw.execute_batch("PRAGMA foreign_keys=OFF")?;
            raw.execute_batch(sql)?;
            drop(raw);
            assert!(Store::open(&tmp.0).is_err());
        }
        Ok(())
    }

    #[test]
    fn incoming_approval_or_disconnect_voids_unsent_payload() {
        for bytes in [
            b"{\"id\":2,\"result\":{}}\n{\"method\":\"ask\",\"id\":44}\n".as_slice(),
            b"{\"id\":2,\"result\":{}}\ninvalid\n",
            b"{\"id\":2,\"result\":{}}\n",
        ] {
            let (tx, _rx) = mpsc::sync_channel(2);
            let gate = Mock::new().gate;
            pump(
                bytes,
                tx,
                gate.clone(),
                Arc::new(std::sync::atomic::AtomicBool::new(false)),
            );
            assert!(gate.claim().is_err());
        }
    }

    #[test]
    fn ambiguous_response_does_not_reach_the_adapter() {
        let gate = Mock::new().gate;
        let (tx, rx) = mpsc::sync_channel(1);
        pump(
            br#"{"id":5,"result":{"data":[{"status":"active","status":"completed"}]}}
"#
            .as_slice(),
            tx,
            gate.clone(),
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
        );
        assert!(rx.try_recv().is_err() && !gate.valid());
    }

    #[test]
    fn writer_rechecks_the_shorter_cutoff_after_dequeue() -> Test {
        for stale in [true, false] {
            let gate = Mock::new().gate;
            let (done, ack) = mpsc::channel();
            let (tx, rx) = mpsc::sync_channel(1);
            let deadline = if stale { Instant::now() } else { gate.expires };
            tx.send(Frame {
                bytes: b"one".to_vec(),
                gate: gate.clone(),
                effect: true,
                deadline,
                done,
            })
            .map_err(|_| FAILURE)?;
            drop(tx);
            let mut bytes = Vec::new();
            write_pipe(&mut bytes, rx);
            assert_eq!(ack.recv()?.is_err(), stale);
            assert_eq!(bytes.is_empty(), stale);
            assert_eq!(gate.cancel(), stale);
            assert!(gate.claim().is_err());
        }
        Ok(())
    }

    #[test]
    fn unresponsive_pipe_fixture() {
        if std::env::var_os("MOTE_TEST_HOLD_PIPE").is_some() {
            std::thread::sleep(Duration::from_secs(10));
        }
    }

    #[test]
    fn supervisor_recovers_its_own_child_even_if_writing_blocks() -> Test {
        let mut child = Command::new(std::env::current_exe()?)
            .args(["--exact", "codex::tests::unresponsive_pipe_fixture"])
            .env("MOTE_TEST_HOLD_PIPE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let gate = Mock::new().gate;
        let start = Instant::now();
        // Keep the test harness output entirely separate from the simulated pipe.
        let stdin = child.stdin.take().ok_or(FAILURE)?;
        let (writer, rx) = mpsc::sync_channel(1);
        let (_tx, messages) = mpsc::sync_channel(2);
        let worker = std::thread::spawn(move || write_pipe(stdin, rx));
        let mut proxy = Proxy {
            process: child,
            gate: gate.clone(),
            messages,
            writer,
            closing: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            end: start + Duration::from_millis(350),
        };
        assert!(proxy.request(3, "turn/interrupt", json!({})).is_err());
        assert!(proxy.request(3, "unknown", json!({})).is_err());
        assert!(gate.valid());
        assert!(
            proxy
                .request(
                    3,
                    "thread/queue/add",
                    json!({"value":"x".repeat(2_000_000)})
                )
                .is_err()
        );
        drop(proxy);
        worker.join().map_err(|_| FAILURE)?;
        assert!(start.elapsed() >= Duration::from_millis(300));
        assert!(start.elapsed() < Duration::from_secs(6));
        Ok(())
    }
}
