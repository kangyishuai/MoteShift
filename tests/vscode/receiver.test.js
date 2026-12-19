'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const net = require('node:net');
const { createInterface } = require('node:readline');
const { once } = require('node:events');
const { fake, Point } = require('./host');
const { decodeText } = require('../../apps/vscode/receiver');

const encode = text => Buffer.from(text).toString('base64');
const timeout = { timeout: 10000 };

async function pair(t, settings = {}) {
    const f = fake({ network: true, ...settings });
    t.after(() => f.dispose());
    await f.invoke('prepare');
    const parts = f.log.writes[0].split('-');
    assert.equal(parts[0], 'MS1');
    const client = net.createConnection({ host: '127.0.0.1', port: Number(parts[1]) });
    t.after(() => client.destroy());
    client.setTimeout(5000, () => client.destroy());
    const errors = [];
    client.on('error', e => { if (e.code !== 'ECONNRESET') errors.push(e); });
    t.after(() => assert.deepEqual(errors, []));
    const input = createInterface({ input: client, crlfDelay: Infinity })[Symbol.asyncIterator]();
    const read = async () => {
        try { return (await input.next()).value; }
        catch (e) { if (e.code !== 'ECONNRESET') throw e; return undefined; }
    };
    await once(client, 'connect');
    assert.equal(await read(), 'MOTESHIFT-EDITOR/1');
    const closed = new Promise(resolve => client.once('close', resolve));
    return { f, client, read, closed, a: parts[2], b: parts[3], port: Number(parts[1]) };
}

async function locate(p) {
    p.client.write('LO');
    p.client.write('OK ' + p.a + '\n');
    const line = (await p.read()).split(' ');
    assert.equal(line[0], 'HERE');
    assert.ok(line[1] === p.b && p.a !== p.b);
    p.exchange = line[2];
    p.remaining = Number(line[3]);
    assert.ok(/^[a-f0-9]{32}$/.test(p.exchange) && p.exchange !== p.b);
    assert.ok(Number(line[3]) > 0 && Number(line[3]) <= 120000);
    assert.deepEqual(line.slice(4, 7), ['6', '1', '5']);
    assert.equal(Buffer.from(line[7], 'base64').toString(), '本地说明.txt');
    assert.equal(line.length, 8);
}

test('real loopback, metadata before body, receipt only stages, explicit insertion exactly once', timeout, async t => {
    const p = await pair(t);
    p.f.window.state.focused = false;
    p.f.window.onDidChangeWindowState.fire();
    await locate(p);
    assert.equal(p.f.log.edits, 0);
    const payload = '仅选区🌲\r\n不要改 0.05';
    p.client.end('OFFER ' + p.exchange + ' ' + encode(payload) + '\n');
    assert.ok(await p.read() === 'STAGED ' + p.exchange);
    await p.closed;
    assert.equal(p.f.log.edits, 0);
    assert.equal(p.f.status.command, 'moteshift.insert');
    p.f.window.state.focused = true;
    await p.f.invoke('insert');
    assert.equal(p.f.text(), '开头🌲仅选区🌲\n不要改 0.05尾巴');
    assert.equal(p.f.log.edits, 1);
});

test('unknown codes, prearranged payload, disallowed controls, non-canonical data and extra packets close', timeout, async t => {
    for (const mode of ['wrong', 'early', 'controls', 'extra', 'utf8', 'oversize', 'http']) {
        const p = await pair(t);
        if (mode === 'http') p.client.write('GET / HTTP/1.1\r\n');
        else if (mode === 'wrong') p.client.write('LOOK ' + 'x'.repeat(32) + '\n');
        else if (mode === 'early') p.client.write('LOOK ' + p.a + '\nOFFER ' + encode('wrong') + '\n');
        else {
            await locate(p);
            const body = { controls: encode('unsafe\u202E'), extra: encode('a') + '\nOFFER ' + encode('b'),
                utf8: '/w==', oversize: encode('a'.repeat(16385)) };
            p.client.write('OFFER ' + p.exchange + ' ' + body[mode] + '\n');
        }
        await p.closed;
        await p.f.invoke('insert');
        assert.equal(p.f.text(), p.f.original);
        assert.equal(p.f.log.edits, 0);
    }
});

test('expiry, cancellation, caret and document changes sever waiting transfers', timeout, async t => {
    for (const mode of ['cancel', 'edit', 'caret', 'timeout']) {
        const p = await pair(t);
        await locate(p);
        if (mode === 'cancel') await p.f.invoke('cancel');
        if (mode === 'edit') p.f.change('用户正在输入');
        if (mode === 'caret') p.f.window.onDidChangeTextEditorSelection.fire({
            textEditor: p.f.editor, selections: [{ active: new Point(0, 1), isEmpty: true }]
        });
        if (mode === 'timeout') {
            p.f.now += 120000;
            p.client.write('OFFER ' + p.exchange + ' ' + encode('late') + '\n');
        }
        await p.closed;
        await p.f.invoke('insert');
        assert.equal(p.f.log.edits, 0);
    }
});

test('a second connection cannot receive the prepared document position', timeout, async t => {
    const p = await pair(t);
    await locate(p);
    const second = net.createConnection({ host: '127.0.0.1', port: p.port });
    t.after(() => second.destroy());
    const refused = await new Promise(resolve => {
        second.on('error', () => resolve(true));
        second.on('data', () => resolve(false));
        second.on('close', () => resolve(true));
    });
    assert.ok(refused);
    await p.f.invoke('cancel');
    await p.closed;
});

test('strict bounded UTF-8 and canonical encoded body', () => {
    for (const input of ['abc', '', ' ', 'YQ===', '/w==', 'YQ==\n', 'YR==', encode('  '),
        encode('a\0b'), encode('a\u200bb'), encode('a\u202eb'), encode('a'.repeat(16385))]) {
        assert.equal(decodeText(input), null);
    }
    assert.equal(decodeText(encode('a'.repeat(16384))).length, 16384);
    assert.equal(decodeText(encode('🌲\r\n字')), '🌲\r\n字');
});

test('time spent in the permission dialog counts against the same deadline', timeout, async t => {
    const p = await pair(t, { ask: (f, _message, label) => { f.now += 100000; return label; } });
    await locate(p);
    assert.equal(p.remaining, 20000);
    await p.f.invoke('cancel');
    await p.closed;
});

test('a stranger cannot consume the real offer or learn the selection', timeout, async t => {
    const p = await pair(t);
    const stray = net.createConnection({ host: '127.0.0.1', port: p.port });
    t.after(() => stray.destroy());
    const greeted = once(stray, 'data');
    await once(stray, 'connect');
    const [line] = await greeted;
    assert.equal(line.toString(), 'MOTESHIFT-EDITOR/1\n');
    const closed = once(stray, 'close');
    stray.write('LOOK ' + 'x'.repeat(32) + '\n');
    await closed;
    await locate(p);
    p.client.write('OFFER ' + p.exchange + ' ' + encode('verified') + '\n');
    assert.ok((await p.read()).startsWith('STAGED '));
    await p.closed;
    assert.equal(p.f.log.edits, 0);
    await p.f.invoke('insert');
    assert.equal(p.f.text(), '开头🌲verified尾巴');
});
