'use strict';

// Small in-memory host. It never loads VS Code or a user's file.
const path = require('node:path');
const { create } = require('../../apps/vscode/controller');

class Point {
    constructor(line, character) { this.line = line; this.character = character; }
    isEqual(other) { return this.line === other?.line && this.character === other?.character; }
}
class Range {
    constructor(start, end) { this.start = start; this.end = end; }
}
class TabInputText {
    constructor(uri) { this.uri = uri; }
}
function signal() {
    const listeners = new Set();
    const add = f => { listeners.add(f); return { dispose: () => listeners.delete(f) }; };
    add.fire = e => { for (const f of [...listeners]) f(e); };
    return add;
}

function fake(options = {}) {
    const original = '开头🌲尾巴';
    let source = original;
    const fileName = path.resolve('synthetic', '本地说明.txt');
    const uri = { scheme: 'file', authority: '', fsPath: fileName, toString: () => 'file:test-fixture' };
    const log = { choices: [], notes: [], warnings: [], writes: [], edits: 0, positions: [] };
    const workspace = {
        isTrusted: true, fs: { isWritableFileSystem: () => true },
        onDidChangeTextDocument: signal(), onDidCloseTextDocument: signal()
    };
    const document = {
        isClosed: false, fileName, uri, languageId: 'plaintext', version: 6, eol: options.crlf ? 2 : 1,
        getText(range) {
            if (!range) throw Error('no full-document reads');
            return source.slice(this.offsetAt(range.start), this.offsetAt(range.end));
        },
        positionAt(i) {
            const lines = source.slice(0, Math.max(0, i)).split(/\r?\n/);
            return new Point(lines.length - 1, lines.at(-1).length);
        },
        offsetAt(p) {
            let start = 0;
            for (let i = 0; i < p.line; i++) start = source.indexOf('\n', start) + 1;
            return Math.min(source.length, start + p.character);
        }
    };
    const at = new Point(0, '开头🌲'.length);
    const editor = {
        document, viewColumn: 1,
        selection: { active: at, isEmpty: true },
        get selections() { return this.multi ? [this.selection, this.selection] : [this.selection]; },
        async edit(build) {
            log.edits++;
            const version = document.version;
            let action;
            const builder = {
                insert(p, text) { action = { range: new Range(p, p), text }; },
                delete(range) { action = { range, text: '' }; }
            };
            options.beforeBuild?.(host);
            build(builder);
            options.beforeCommit?.(host);
            if (!action || version !== document.version || options.reject) return false;
            const { range, text } = action;
            const offset = document.offsetAt(range.start), end = document.offsetAt(range.end);
            log.positions.push([offset, end]);
            source = source.slice(0, offset) + text + source.slice(end);
            document.version++;
            editor.selection = { isEmpty: true, active: document.positionAt(offset + text.length) };
            if (!options.silent) workspace.onDidChangeTextDocument.fire({ document,
                contentChanges: [{ rangeOffset: offset, rangeLength: end - offset, text: options.different ? 'different' : text }] });
            window.onDidChangeTextEditorSelection.fire({ textEditor: editor, selections: editor.selections });
            if (options.failAfter) throw Error('synthetic lost acknowledgement');
            return true;
        }
    };
    const table = new Map();
    const status = { visible: false, hide() { this.visible = false; }, show() { this.visible = true; }, dispose() {} };
    const window = {
        activeTextEditor: editor, visibleTextEditors: [editor], state: { focused: true },
        tabGroups: { activeTabGroup: { activeTab: { input: new TabInputText(uri) } } },
        createStatusBarItem: () => status,
        createQuickPick() {
            const picker = {
                items: [], activeItems: [], selectedItems: [], value: '',
                onDidAccept: signal(), onDidHide: signal(), onDidChangeValue: signal(),
                show() {
                    host.picker = this;
                    const yes = this.items.at(-1);
                    log.choices.push([this.title, this.items.map(x => x.label)]);
                    queueMicrotask(async () => {
                        if (this.disposed) return;
                        const choice = options.ask ? await options.ask(host, this.title, yes.label) : yes.label;
                        if (this.disposed) return;
                        this.selectedItems = [choice === yes.label ? yes : this.items[0]];
                        this.onDidAccept.fire();
                    });
                },
                hide() { this.onDidHide.fire(); },
                dispose() { this.disposed = true; }
            };
            return picker;
        },
        onDidChangeActiveTextEditor: signal(), onDidChangeVisibleTextEditors: signal(),
        onDidChangeTextEditorSelection: signal(), onDidChangeWindowState: signal(),
        async showInformationMessage(title) { log.notes.push(title); },
        async showWarningMessage(text) { log.warnings.push(text); }
    };
    const api = {
        UIKind: { Desktop: 1 }, StatusBarAlignment: { Right: 2 }, EndOfLine: { LF: 1, CRLF: 2 },
        Range, TabInputText, window, workspace,
        env: { uiKind: 1, clipboard: { async writeText(value) {
            if (options.noCopy) throw Error('clipboard unavailable');
            log.writes.push(value);
        } } },
        commands: { registerCommand(name, f) { table.set(name, f); return { dispose: () => table.delete(name) }; } }
    };
    const host = {
        original, api, editor, doc: document, window, workspace, status, log,
        now: 10, wall: 100000, text: () => source, invoke: name => table.get('moteshift.' + name)(),
        change(text) {
            source = text; document.version++;
            workspace.onDidChangeTextDocument.fire({ document, contentChanges: [{ text }] });
        },
        activate() {
            const listen = options.network ? undefined : (data, owner) => {
                host.location = data;
                host.owner = owner;
                return { ready: Promise.resolve('synthetic-code'), stop: () => { host.closed = true; owner.stopped(); } };
            };
            host.controller = create(api, { listen, now: () => host.now, wall: () => host.wall });
        },
        dispose() { host.controller?.dispose(); }
    };
    host.activate();
    return host;
}
module.exports = { fake, Point };
