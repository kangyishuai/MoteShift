'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const { fake, Point } = require('./host');
const { capture, commit } = require('../../apps/vscode/target');
const { pages } = require('../../apps/vscode/controller');

function host(t, settings) {
    const f = fake(settings);
    t.after(() => f.dispose());
    return f;
}
async function prepare(f, text = '仅插入这一句') {
    await f.invoke('prepare');
    assert.equal(f.log.writes.length, 1);
    assert.equal(f.owner.stage(text, 120000), true);
    assert.equal(f.text(), f.original);
}

test('requires a trusted local ordinary single-caret text editor', async t => {
    const f = host(t);
    assert.equal(capture(f.api).data.column, 5);
    for (const mismatch of [
        v => { v.api.workspace.isTrusted = false; },
        v => { v.api.env.remoteName = 'remote'; },
        v => { v.api.env.uiKind = 2; },
        v => { v.editor.multi = true; },
        v => { v.editor.selection.isEmpty = false; },
        v => { v.doc.uri.scheme = 'untitled'; },
        v => { v.doc.uri.authority = 'remote'; },
        v => { v.doc.fileName += '.sh'; },
        v => { v.doc.languageId = 'javascript'; },
        v => { v.window.tabGroups.activeTabGroup.activeTab.input = {}; },
        v => { v.workspace.fs.isWritableFileSystem = () => false; },
        v => { v.window.visibleTextEditors = []; },
        v => { v.window.state.focused = false; }
    ]) {
        const fixture = host(t);
        mismatch(fixture);
        await fixture.invoke('prepare');
        assert.equal(fixture.log.writes.length, 0);
        assert.equal(fixture.log.edits, 0);
    }
});

test('exact range, emoji and CRLF, no double apply, only the inserted bytes are removed', async t => {
    const f = host(t, { crlf: true });
    await prepare(f, '请保留 Git 0.05\n第二行🌱');
    assert.deepEqual(f.location, { name: '本地说明.txt', line: 1, column: 5, version: 6 });
    assert.equal(f.owner.stage('duplicate', 120000), false);
    await Promise.all([f.invoke('insert'), f.invoke('insert')]);
    const inserted = '请保留 Git 0.05\r\n第二行🌱';
    assert.equal(f.text(), '开头🌲' + inserted + '尾巴');
    assert.equal(f.log.edits, 1);
    await f.invoke('insert');
    assert.equal(f.log.edits, 1);
    assert.equal(f.status.command, 'moteshift.undo');
    await f.invoke('undo');
    await f.invoke('undo');
    assert.equal(f.text(), f.original);
    assert.deepEqual(f.log.positions, [[4, 4], [4, 4 + inserted.length]]);
    assert.equal(f.log.edits, 2);
});

test('old editor, active tab, selection, document and expiry revoke without any writing', async t => {
    for (const invalidate of [
        f => { f.window.activeTextEditor = { ...f.editor }; },
        f => { f.window.tabGroups.activeTabGroup.activeTab = { ...f.window.tabGroups.activeTabGroup.activeTab }; },
        f => { f.edited = true; f.change(f.original); },
        f => { f.doc.isClosed = true; },
        f => { f.editor.selection.active = new Point(0, 1); },
        f => { f.window.onDidChangeActiveTextEditor.fire({ ...f.editor }); },
        f => { f.window.onDidChangeTextEditorSelection.fire({ textEditor: f.editor, selections: [
            { isEmpty: true, active: new Point(0, 2) }] }); },
        f => { f.window.onDidChangeVisibleTextEditors.fire([]); },
        f => { f.window.state.focused = false; },
        f => { f.now = 120010; },
        f => { f.wall += 120010; },
        f => { f.wall -= 1; },
        f => { f.api.workspace.isTrusted = false; },
        f => f.invoke('cancel')
    ]) {
        const fixture = host(t);
        await prepare(fixture);
        await invalidate(fixture);
        await fixture.invoke('insert');
        assert.equal(fixture.log.edits, 0);
        assert.equal(fixture.text(), fixture.original);
    }
});

test('the preview is explicit on both ends and a cancelled modal does not authorize a later command', async t => {
    const deny = host(t, { ask: () => undefined });
    await deny.invoke('prepare');
    assert.equal(deny.log.writes.length, 0);
    const f = host(t, { ask: (_host, _title, action) => action === '准备接收并复制接收码' ? action : undefined });
    await prepare(f);
    await f.invoke('insert');
    await f.invoke('insert');
    assert.equal(f.log.edits, 0);
    const missingClipboard = host(t, { noCopy: true });
    await missingClipboard.invoke('prepare');
    assert.equal(missingClipboard.closed, true);
    assert.equal(missingClipboard.owner.stage('test', 1000), false);
});

test('a host effect followed by failure or missing acknowledgement cannot be retried or guessed', async t => {
    for (const setting of ['silent', 'different', 'failAfter', 'reject']) {
        const f = host(t, { [setting]: true });
        await prepare(f);
        await f.invoke('insert');
        assert.ok(f.log.warnings.some(x => x.includes('核对')));
        await f.invoke('insert');
        await f.invoke('undo');
        assert.equal(f.log.edits, 1);
        assert.equal(f.text(), setting === 'reject' ? f.original : '开头🌲仅插入这一句尾巴');
    }
});

test('re-check in the builder, require host version check and consume before callback', async t => {
    for (const settings of [
        { beforeBuild: f => { f.editor.selection.active = new Point(0, 0); } },
        { beforeCommit: f => f.change(f.original) }
    ]) {
        const f = host(t, settings);
        const action = { target: capture(f.api), text: 'new', used: false };
        const first = await commit(f.api, action, () => true);
        assert.notEqual(first.state, 'inserted');
        assert.equal((await commit(f.api, action, () => true)).state, 'stale');
        assert.equal(f.log.edits, 1);
        assert.deepEqual(f.log.positions, []);
    }
});

test('subsequent edit, even edited back to the same bytes, revokes undo', async t => {
    const f = host(t);
    await prepare(f);
    await f.invoke('insert');
    const after = f.text();
    f.change(after + '修改');
    f.change(after);
    await f.invoke('undo');
    assert.equal(f.log.edits, 1);
    assert.equal(f.text(), after);
});

test('review pages preserve all normalized text and cannot skip the final approval', async t => {
    const long = ('段落🌲\r\n' + '长'.repeat(140)).repeat(15);
    assert.equal(pages(long).join(''), long.replace(/\r\n/g, '\n'));
    const f = host(t, { ask: (_host, _title, action) => action === '只插入到原位置' ? undefined : action });
    await prepare(f, long);
    await f.invoke('insert');
    assert.ok(f.log.choices.length > 3);
    assert.equal(f.log.edits, 0);
});

test('a blur event during approval cannot be masked by immediately regaining focus', async t => {
    const f = host(t, { ask: (f, _title, action) => {
        if (action === '只插入到原位置') {
            f.window.onDidChangeWindowState.fire({ focused: false });
            f.window.onDidChangeWindowState.fire({ focused: true });
        }
        return action;
    } });
    await prepare(f);
    await f.invoke('insert');
    assert.equal(f.log.edits, 0);
});

test('once admitted, expired or interrupted edits require inspection and grant no undo', async t => {
    for (const change of [
        f => { f.now += 120001; },
        f => f.window.onDidChangeWindowState.fire({ focused: false }),
        f => f.window.onDidChangeActiveTextEditor.fire({ ...f.editor }),
        f => f.window.onDidChangeTextEditorSelection.fire({ textEditor: f.editor,
            selections: [{ isEmpty: true, active: new Point(0, 0) }] })
    ]) {
        const f = host(t, { beforeCommit: change });
        await prepare(f);
        await f.invoke('insert');
        assert.notEqual(f.text(), f.original);
        assert.ok(f.log.warnings.some(m => m.includes('核对')));
        assert.equal(f.status.visible, false);
        await f.invoke('undo');
        assert.equal(f.log.edits, 1);
    }
});

test('unanswered review is wiped and releases the command on blur or explicit cancellation', async t => {
    for (const cancel of [false, true]) {
        const f = host(t, { ask: (_f, _title, action) =>
            action === '只插入到原位置' ? new Promise(() => {}) : action });
        await prepare(f);
        const busy = f.invoke('insert');
        await new Promise(resolve => setImmediate(resolve));
        const sheet = f.picker;
        assert.ok(sheet.items.some(v => v.label.includes('仅插入这一句')));
        if (cancel) await f.invoke('cancel');
        else f.window.onDidChangeWindowState.fire({ focused: false });
        await busy;
        assert.equal(sheet.disposed, true);
        assert.equal(sheet.items.length, 0);
        assert.equal(sheet.title, '');
        assert.equal(f.log.edits, 0);
        await f.invoke('prepare');
        assert.equal(f.log.writes.length, 2);
    }
});
test('display strings cannot add a confirmation button or hide the text behind an icon', () => {
    const { previewRows } = require('../../apps/vscode/controller');
    const text = previewRows('$(check)  只插入到原位置\n\n下一行');
    assert.ok(!text.some(x => x.label.includes('$(')));
    assert.equal(text.length, 3);
    assert.ok(text[0].label.includes('␠␠'));
    assert.ok(text.every(x => x.label.startsWith('│')));
});
