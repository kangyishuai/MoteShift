// This host is compiled into a test fixture as text and copied only into
// the isolated test tree. Never consult a real profile or read user data.
'use strict';
const fs = require('node:fs');
const assert = require('node:assert/strict');
const readline = require('node:readline');
const path = require('node:path');

assert.deepEqual(process.argv.slice(2), ['--profile', 'acp']);
assert.equal(process.env.NODE_OPTIONS, undefined);
assert.equal(path.basename(process.env.DSH_HOME), 'fixture-home');
assert.equal(path.basename(process.cwd()), 'test project');
assert.equal(fs.readFileSync('synthetic-only', 'utf8'), 'ready');

const scenario = fs.readFileSync('case', 'utf8');
const lines = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
let step = 0;
lines.on('line', raw => {
    const msg = JSON.parse(raw);
    fs.appendFileSync('calls', msg.method + '\n');
    assert.equal(msg.jsonrpc, '2.0');
    assert.equal(raw.includes('private-thread-6'), false);
    assert.equal(raw.includes('never-send'), false);
    const reply = result => process.stdout.write(JSON.stringify({jsonrpc:'2.0', id:msg.id,result})+'\n');
    if (step++ === 0) {
        assert.equal(msg.method, 'initialize');
        assert.deepEqual(msg.params.clientCapabilities, {});
        assert.equal(msg.params.protocolVersion, 1);
        if (scenario === 'offer') {
            process.stdout.write(JSON.stringify({jsonrpc:'2.0', id:msg.id, method:'session/request_permission'})+'\n');
            return;
        }
        if (scenario === 'hang') return;
        reply({protocolVersion:1, agentInfo:{name:'deepseek-harness-acp',version:'test'},
            agentCapabilities:{sessionCapabilities:{list:{}}}, authMethods:[]});
        return;
    }
    assert.equal(msg.method, 'session/list');
    assert.equal(path.basename(msg.params.cwd),'test project');
    if (step === 2) {
        assert.equal(msg.params.cursor,undefined);
        reply({sessions:[{sessionId:scenario.startsWith('missing')?'other':'private-thread-6',cwd:msg.params.cwd,title:'hidden',updatedAt:'2025-01-02T03:04:05Z'}], nextCursor:'next'});
        return;
    }
    assert.equal(step,3);
    assert.equal(msg.params.cursor, 'next');
    reply({sessions:[{sessionId:scenario==='conflict'?'private-thread-6':'d5',cwd:msg.params.cwd}]});
});
lines.on('close',()=>{
    if (scenario==='bad-exit'||scenario==='missing-error') process.exitCode=3;
    if (scenario==='extra'||scenario==='missing-extra') process.stdout.write('{"method":"unexpected"}\n');
});
