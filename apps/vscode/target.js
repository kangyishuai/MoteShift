'use strict';

// Default to a local text editor with exactly one empty caret. Neither
// the text around the caret nor a path is sent to the other application.
const path = require('node:path');
const { safeText } = require('./receiver');

function capture(api, focused = true) {
    const w = api.window, env = api.env;
    if (!api.workspace.isTrusted || env.remoteName || env.uiKind !== api.UIKind.Desktop ||
        (focused && !w.state.focused)) return null;
    const editor = w.activeTextEditor, doc = editor?.document;
    if (!doc || doc.isClosed || doc.uri.scheme !== 'file' || doc.uri.authority ||
        !path.isAbsolute(doc.fileName) || /^[\\/]{2}/.test(doc.fileName) ||
        api.workspace.fs.isWritableFileSystem('file') !== true) return null;
    const tab = w.tabGroups.activeTabGroup.activeTab;
    if (!tab || !(tab.input instanceof api.TabInputText) || tab.input.uri.toString() !== doc.uri.toString() ||
        !editor.viewColumn || !w.visibleTextEditors.includes(editor)) return null;
    const name = path.basename(doc.fileName);
    if (!safeText(doc.fileName) || name.trim() !== name || Buffer.byteLength(name) > 160 ||
        name.startsWith('.') || /[\\/]/.test(name) ||
        !(doc.languageId === 'plaintext' && /\.txt$/i.test(name) ||
          doc.languageId === 'markdown' && /\.(?:md|markdown)$/i.test(name))) return null;
    if (editor.selections.length !== 1 || !editor.selection.isEmpty ||
        !Number.isSafeInteger(doc.version) || doc.version < 1) return null;
    const at = editor.selection.active, offset = doc.offsetAt(at);
    if (!doc.positionAt(offset).isEqual(at)) return null;
    const data = { name, line: at.line + 1, column: at.character + 1, version: doc.version };
    return { data, doc, editor, tab, uri: doc.uri.toString(), at, offset, column: editor.viewColumn };
}

function sameEditor(previous, now) {
    return !!now && previous.doc === now.doc && previous.editor === now.editor && previous.tab === now.tab &&
        previous.uri === now.uri && previous.column === now.column;
}

function current(api, target, focused = true) {
    const now = capture(api, focused);
    return sameEditor(target, now) && target.data.version === now.data.version &&
        target.offset === now.offset && target.at.isEqual(now.at);
}

function lineEndings(api, doc, text) {
    return text.replace(/\r\n?|\n/g, doc.eol === api.EndOfLine.CRLF ? '\r\n' : '\n');
}

function positionText(t) {
    return t.doc.fileName + '\n第 ' + t.data.line + ' 行，第 ' + t.data.column +
        ' 列 · 版本 ' + t.data.version;
}

// One explicit authority per action. Mark it used before entering the edit
// callback, including when the host reports an error after applying the edit.
async function commit(api, action, allowed) {
    if (action.used || !allowed() || !current(api, action.target)) return { state: 'stale' };
    const target = action.target, doc = target.doc;
    const undo = !!action.range;
    const text = lineEndings(api, doc, action.text);
    if (undo && doc.getText(action.range) !== text) return { state: 'stale' };
    action.used = true;
    let admitted = false, observations = 0, appliedExactly = false;
    const watcher = api.workspace.onDidChangeTextDocument(event => {
        if (event.document !== doc || !event.contentChanges.length) return;
        observations++;
        const [change] = event.contentChanges;
        const start = undo ? doc.offsetAt(action.range.start) : target.offset;
        appliedExactly = admitted && event.contentChanges.length === 1 &&
            doc.version === target.data.version + 1 && change.rangeOffset === start &&
            change.rangeLength === (undo ? text.length : 0) &&
            change.text === (undo ? '' : text);
    });
    try {
        const applied = await target.editor.edit(builder => {
            if (admitted || !allowed() || !current(api, target)) return;
            if (undo && doc.getText(action.range) !== text) return;
            admitted = true;
            if (undo) builder.delete(action.range);
            else builder.insert(target.at, text);
        }, { undoStopBefore: true, undoStopAfter: true });
        if (!admitted) return { state: 'stale' };
        if (applied !== true || observations !== 1 || !appliedExactly ||
            doc.version !== target.data.version + 1) return { state: 'unknown' };
        const now = capture(api);
        if (!sameEditor(target, now)) return { state: 'unknown' };
        if (undo) return { state: 'removed' };
        const end = doc.positionAt(target.offset + text.length);
        if (doc.offsetAt(end) !== target.offset + text.length) return { state: 'unknown' };
        const range = new api.Range(target.at, end);
        if (doc.getText(range) !== text) return { state: 'unknown' };
        if (now.offset !== target.offset && now.offset !== target.offset + text.length) {
            return { state: 'inserted' };
        }
        return { state: 'inserted', undo: { target: now, range, text, used: false } };
    } catch {
        return { state: admitted ? 'unknown' : 'stale' };
    } finally {
        watcher.dispose();
    }
}

module.exports = { capture, current, sameEditor, lineEndings, positionText, commit };
