'use strict';

// One opt-in, loopback-only connection. Never discover peers, follow
// addresses or persist the code, document information or transferred text.
const net = require('node:net');
const { randomBytes } = require('node:crypto');
const { performance } = require('node:perf_hooks');
const { TextDecoder } = require('node:util');

const ttl = 120000;
const maxBytes = 16384;
const safeText = text => typeof text === 'string' && !!text.trim() &&
    Buffer.byteLength(text) <= maxBytes &&
    !/[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F-\u009F\u00AD\u061C\u180E\u200B-\u200F\u2028-\u202E\u2060-\u206F\uFEFF\uFFFD]/u.test(text);

function decodeText(encoded) {
    if (!/^[A-Za-z0-9+/]+={0,2}$/.test(encoded)) return null;
    const data = Buffer.from(encoded, 'base64');
    try {
        if (data.length > maxBytes || data.toString('base64') !== encoded) return null;
        const body = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(data);
        return safeText(body) ? body : null;
    } catch {
        return null;
    } finally {
        data.fill(0);
    }
}

// All input is ASCII framed and bounded. The sender must wait for the
// location response, then for the user to approve the specific text.
function listen(location, owner, options = {}) {
    const now = options.now || (() => performance.now());
    const started = now(), until = Math.min(started + ttl, options.until ?? Infinity);
    const request = randomBytes(16).toString('hex');
    const response = randomBytes(16).toString('hex');
    const exchange = randomBytes(16).toString('hex');
    const server = net.createServer();
    const candidates = new Map();
    let socket, timer, resolveReady;
    let step = 'opening', pending = Buffer.alloc(0);
    const ready = new Promise(resolve => { resolveReady = resolve; });
    const open = () => !['closed', 'staged'].includes(step) && now() >= started &&
        now() < until && owner.available();
    const closeListener = () => {
        if (server.listening) server.close();
    };
    function stop() {
        if (step === 'closed' || step === 'staged') return;
        step = 'closed';
        pending.fill(0);
        clearTimeout(timer);
        closeListener();
        for (const release of candidates.values()) release();
        if (socket) socket.destroy();
        resolveReady(null);
        owner.stopped();
    }
    function stage(encoded) {
        const body = decodeText(encoded);
        if (!body || !open() || !owner.stage(body, until)) return stop();
        // Once the owning editor accepts a preview the sender must not retry,
        // even if this acknowledgement is lost.
        step = 'staged';
        clearTimeout(timer);
        closeListener();
        socket.setTimeout(1500, () => socket.destroy());
        socket.end('STAGED ' + exchange + '\n', () => socket.destroy());
    }
    function data(chunk) {
        if (!open() || step !== 'offer') return stop();
        const capacity = 21888;
        if (pending.length + chunk.length > capacity) return stop();
        for (const b of chunk) if ((b < 32 && b !== 10) || b > 126) return stop();
        const old = pending;
        pending = Buffer.concat([old, chunk]);
        old.fill(0);
        const end = pending.indexOf(10);
        if (end === -1) return;
        if (end !== pending.length - 1) return stop();
        const line = pending.toString('ascii', 0, end);
        pending.fill(0);
        pending = Buffer.alloc(0);
        const header = 'OFFER ' + exchange + ' ';
        if (!line.startsWith(header)) return stop();
        stage(line.slice(header.length));
    }

    function approved(client) {
        step = 'reply';
        socket = client;
        closeListener();
        for (const release of candidates.values()) release();
        const remaining = Math.floor(until - now());
        if (remaining <= 0 || !open()) return stop();
        const label = Buffer.from(location.name, 'utf8').toString('base64');
        const reply = ['HERE', response, exchange, remaining, location.version, location.line, location.column, label].join(' ');
        client.on('error', stop);
        client.on('close', stop);
        client.on('end', stop);
        client.on('data', chunk => {
            try { data(chunk); } catch { stop(); }
        });
        client.write(reply + '\n', () => {
            if (step !== 'reply' || !open()) return stop();
            step = 'offer';
        });
    }
    server.on('error', stop);
    server.maxConnections = 4;
    server.on('connection', client => {
        if (step !== 'ready' || candidates.size >= 4 || client.remoteAddress !== '127.0.0.1' || !open()) {
            client.destroy();
            return;
        }
        // A stray loopback connection cannot consume the intended viewer's
        // grant. Bound each candidate independently with an absolute cutoff.
        const end = Math.min(until, now() + 4000);
        const head = Buffer.alloc(38);
        let length = 0;
        const timeout = setTimeout(reject, 4000);
        function clear() {
            clearTimeout(timeout);
            candidates.delete(client);
            head.fill(0);
            client.off('data', identify);
            client.off('close', reject);
            client.off('end', reject);
            client.off('error', reject);
        }
        function reject() {
            clear();
            client.destroy();
        }
        function identify(chunk) {
            if (step !== 'ready' || !open() || now() >= end || length + chunk.length > head.length) return reject();
            chunk.copy(head, length);
            length += chunk.length;
            const last = head.subarray(0, length).indexOf(10);
            if (last === -1 && length < head.length) return;
            if (last !== head.length - 1 || !head.equals(Buffer.from('LOOK ' + request + '\n'))) return reject();
            clear();
            approved(client);
        }
        candidates.set(client, reject);
        client.setNoDelay(true);
        client.on('error', reject);
        client.on('end', reject);
        client.on('close', reject);
        client.on('data', identify);
        client.write('MOTESHIFT-EDITOR/1\n');
    });
    timer = setTimeout(stop, Math.max(0, until - started));
    server.listen({ host: '127.0.0.1', port: 0, exclusive: true, backlog: 1 }, () => {
        if (step !== 'opening' || !open()) {
            closeListener();
            return stop();
        }
        const endpoint = server.address();
        if (!endpoint || endpoint.address !== '127.0.0.1' || endpoint.port < 1024) return stop();
        step = 'ready';
        resolveReady(['MS1', endpoint.port, request, response].join('-'));
    });
    return { ready, stop, until };
}

module.exports = { listen, decodeText, safeText, ttl };
