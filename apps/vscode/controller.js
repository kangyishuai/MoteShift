'use strict';

const { performance } = require('node:perf_hooks');
const { listen, ttl } = require('./receiver');
const { capture, current, positionText, commit, lineEndings } = require('./target');

// The extension host owns exactly one volatile target. Editor identity and
// selection are never chosen by a network message or a command argument.
function pages(text) {
    const result = [];
    let chunk = '', lines = 1;
    for (const ch of text.replace(/\r\n?/g, '\n')) {
        if (chunk.length >= 400 || (ch === '\n' && lines >= 9)) {
            result.push(chunk);
            chunk = '';
            lines = 1;
        }
        chunk += ch;
        if (ch === '\n') lines++;
    }
    if (chunk) result.push(chunk);
    return result;
}

// QuickPick can be explicitly cleared when focus or authorization expires.
// Untrusted values appear as quoted data lines, never as selectable actions.
function previewRows(detail) {
    const rows = [];
    for (const line of detail.replace(/\r\n?/g, '\n').split('\n')) {
        const chars = [...line];
        for (let i = 0; i < Math.max(1, chars.length); i += 26) {
            const text = chars.slice(i, i + 26).join('');
            const printable = JSON.stringify(text).replace(/\$\(/g, '\\u0024(')
                .replace(/ {2,}/g, spaces => '␠'.repeat(spaces.length));
            rows.push({ label: (i ? '↳ ' : '│ ') + printable, alwaysShow: true });
        }
    }
    return rows;
}

function ask(w, item, title, detail, label) {
    return new Promise(resolve => {
        const panel = w.createQuickPick();
        const yes = { label, alwaysShow: true };
        const no = { label: '取消本次操作', alwaysShow: true };
        const rows = previewRows(detail);
        panel.title = title;
        panel.placeholder = '查看各行，选底部操作确认。↳ 表示续行，␠ 表示连续空格';
        panel.canSelectMany = false;
        panel.ignoreFocusOut = false;
        panel.items = [no, ...rows, yes];
        panel.activeItems = [no];
        let closed = false;
        const finish = result => {
            if (closed) return;
            closed = true;
            item.hide = undefined;
            panel.items = [];
            panel.title = '';
            panel.value = '';
            panel.hide();
            panel.dispose();
            resolve(result);
        };
        item.hide = () => finish(undefined);
        panel.onDidChangeValue(value => { if (value) finish(undefined); });
        panel.onDidHide(() => finish(undefined));
        panel.onDidAccept(() => {
            const choice = panel.selectedItems[0];
            if (choice === yes && !panel.value) finish(label);
            else if (choice === no) finish(undefined);
        });
        panel.show();
    });
}

function create(api, options = {}) {
    const tick = options.now || (() => performance.now());
    const wall = options.wall || (() => Date.now());
    // Monotonic timers may pause during system sleep. Check both clocks
    // and refuse to extend an existing authorization on clock rollback.
    const now = () => {
        const elapsed = tick();
        if (!active) return elapsed;
        const system = wall();
        if (system < active.lastWall || elapsed < active.start) return Infinity;
        active.lastWall = system;
        return Math.max(elapsed, active.start + (system - active.wall));
    };
    const open = options.listen || listen;
    const w = api.window;
    const status = w.createStatusBarItem(api.StatusBarAlignment.Right, 40);
    status.name = '轻遥';
    const disposables = [status];
    let active, processing = false, disposed = false;
    const note = message => {
        if (!disposed) void w.showInformationMessage(message);
    };
    const warn = message => {
        if (!disposed) void w.showWarningMessage(message);
    };
    function show(title, command, tip) {
        status.text = title;
        status.command = 'moteshift.' + command;
        status.tooltip = tip;
        status.show();
    }
    function clear(item = active) {
        if (!item || active !== item) return;
        active = null;
        clearTimeout(item.timer);
        item.hide?.();
        status.hide();
        item.connection?.stop();
        item.text = '';
    }
    function usable(item, focus = false) {
        if (disposed || active !== item || !item || item.interrupted || now() >= item.until || now() < item.start) return false;
        try { return current(api, item.target, focus); } catch { return false; }
    }
    function begin(target, state) {
        const start = now();
        const initial = wall();
        const item = { target, state, start, until: start + ttl, wall: initial, lastWall: initial, used: false };
        active = item;
        item.timer = setTimeout(() => {
            if (active !== item) return;
            clear(item);
            warn('轻遥本次操作已过期。请检查原文档，不会自动重试。');
        }, ttl);
        return item;
    }
    function refuse(item) {
        if (active === item) {
            clear(item);
            warn('文档、位置或授权已变化。请在原文档重新准备。');
        }
    }
    async function prepare() {
        if (active) return warn('已有接收或撤回机会。请先确认或取消。');
        const target = capture(api);
        if (!target) return warn('请在本机可信工作区打开可写的 .txt 或 Markdown 文件，停在一个空光标处。');
        const item = begin(target, 'preparing');
        const label = '准备接收并复制接收码';
        const selected = await ask(w, item, '允许本机轻遥在此处准备一段文字吗？',
            positionText(target) +
                '\n\n临时监听本机回环地址，接收码会替换剪贴板内容，其他应用也可能读取。核对时只向持码程序提供文件名、行列和版本。' +
                '\n请在两分钟内完成。插入前还需在此确认，不会自动保存或提交。', label);
        if (selected !== label) return clear(item);
        if (!usable(item, true)) return refuse(item);
        item.state = 'waiting';
        item.connection = open(target.data, {
            available: () => item.state === 'waiting' && usable(item),
            stage: (body, until) => {
                if (!usable(item) || item.state !== 'waiting') return false;
                item.until = Math.min(item.until, until);
                item.text = body;
                item.state = 'staged';
                show('$(checklist) 轻遥 · 核对插入', 'insert', '点击查看收到的文字，尚未写入');
                return true;
            },
            stopped: () => {
                if (active === item && item.state === 'waiting') {
                    clear(item);
                    warn('接收已结束，未插入文字。需要时请重新准备。');
                }
            }
        }, { now, until: item.until });
        const ticket = await item.connection.ready;
        if (!ticket || !usable(item, true) || item.state !== 'waiting') return refuse(item);
        await api.env.clipboard.writeText(ticket);
        if (!usable(item)) return refuse(item);
        if (item.state === 'waiting') {
            show('$(radio-tower) 轻遥 · 等待接收', 'cancel', '接收码已复制。点此取消本次接收。');
            note('接收码已复制。去轻遥的语音草稿里选「交给编辑器」，完成后回来核对。');
        }
    }
    async function review(undo) {
        const item = active;
        if (!item || item.state !== (undo ? 'undo' : 'staged')) {
            return warn(undo ? '没有可以安全撤回的插入。' : '还没有待核对的文字。');
        }
        if (!usable(item, true)) return refuse(item);
        item.state = 'reviewing';
        show('$(close) 轻遥 · 取消', 'cancel', '仅取消尚未开始的操作');
        const chunks = pages(item.text);
        if (!chunks.length) return refuse(item);
        for (const [index, chunk] of chunks.entries()) {
            const action = index + 1 < chunks.length ? '下一页' : undo ? '只撤回这段' : '只插入到原位置';
            const title = (undo ? '核对要撤回的文字' : '核对插入内容') +
                ' · ' + (index + 1) + ' / ' + chunks.length;
            const detail = positionText(item.target) + '\n\n' + chunk +
                '\n\n请核对来源。只修改这份文档，不运行或提交。系统自动保存与其他扩展仍可能生效。';
            const choice = await ask(w, item, title, detail, action);
            if (choice !== action) return clear(item);
            if (!usable(item, true)) return refuse(item);
        }
        item.expectedCaret = undo ? item.target.doc.offsetAt(item.range.start) :
            item.target.offset + lineEndings(api, item.target.doc, item.text).length;
        item.state = 'writing';
        status.hide();
        const result = await commit(api, item, () => usable(item, true));
        if (active !== item || item.interrupted || now() >= item.until || now() < item.start || !w.state.focused) {
            clear(item);
            warn('本次操作已结束，请在原文档核对实际结果。');
            return;
        }
        clear(item);
        if (result.state === 'inserted') {
            if (result.undo) {
                Object.assign(begin(result.undo.target, 'undo'), result.undo);
                show('$(discard) 轻遥 · 撤回这段', 'undo', '未继续编辑时，核对后仅移除刚插入的一段');
            }
            note('文字已插入原文档。');
        } else if (result.state === 'removed') note('已撤回本次插入。');
        else if (result.state === 'unknown') warn('未能确认结果，请到原文档核对。不会自动重试或撤回。');
        else warn('原位置已变化，未提交编辑。');
    }
    function changed() {
        const item = active;
        if (!item || item.state === 'writing') return;
        if (!usable(item, item.state === 'reviewing' || item.state === 'preparing')) {
            if (item.state === 'undo') clear(item);
            else refuse(item);
        }
    }
    // Invalidate on the event itself. By the time a callback runs the
    // user may already be back in a visually identical tab or selection.
    const observe = left => event => {
        const item = active;
        if (!item) return;
        if (item.state === 'writing') {
            if (left(event, item.target, item)) item.interrupted = true;
            return;
        }
        if (left(event, item.target, item)) {
            if (item.state === 'undo') clear(item);
            else refuse(item);
        } else changed();
    };
    disposables.push(
        w.onDidChangeActiveTextEditor(observe((e, t) => e !== t.editor)),
        w.onDidChangeVisibleTextEditors(observe((views, t) => !views.includes(t.editor))),
        w.onDidChangeWindowState(observe((event, _t, item) =>
            event?.focused === false && !['waiting', 'staged'].includes(item.state))),
        w.onDidChangeTextEditorSelection(observe((e, t, item) => {
            if (e.textEditor !== t.editor) return false;
            if (e.selections.length !== 1 || !e.selections[0].isEmpty) return true;
            const pos = e.selections[0].active;
            if (item.state === 'writing' && t.doc.version === t.data.version + 1 &&
                t.doc.offsetAt(pos) === item.expectedCaret) return false;
            return !pos.isEqual(t.at);
        })),
        api.workspace.onDidChangeTextDocument(observe((e, t, item) =>
            item.state !== 'writing' && e.document === t.doc && !!e.contentChanges.length)),
        api.workspace.onDidCloseTextDocument(observe((doc, t) => doc === t.doc))
    );
    function cancel() {
        if (!active) return;
        const writing = active.state === 'writing';
        clear();
        if (writing) warn('可能已经写入，请核对原文档。');
        else note('本次接收或撤回已取消。原文档保持不变。');
    }
    const commands = { prepare, cancel, insert: () => review(false), undo: () => review(true) };
    for (const [name, operation] of Object.entries(commands)) {
        disposables.push(api.commands.registerCommand('moteshift.' + name, async () => {
            if (disposed) return;
            if (name === 'cancel') return cancel();
            if (processing) return;
            processing = true;
            try { await operation(); }
            catch {
                clear();
                warn('操作未能确认，请检查原文档。不会自动重试。');
            } finally { processing = false; }
        }));
    }
    return {
        dispose() {
            if (disposed) return;
            disposed = true;
            clear();
            for (const item of disposables) item.dispose();
        }
    };
}

module.exports = { create, pages, previewRows };
