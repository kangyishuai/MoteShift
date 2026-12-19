'use strict';

// Real extension controller and loopback listener. Only the editor,
// clipboard, selections and user choices are in-memory fixtures.
const { fake } = require('./host');
const { setTimeout: pause } = require('node:timers/promises');

async function check(mode) {
    const f = fake({ network: true });
    const deadline = Date.now() + 10000;
    try {
        await f.invoke('prepare');
        if (!f.log.writes[0]) throw Error();
        process.stdout.write(f.log.writes[0] + '\n');
        while (Date.now() < deadline) {
            if (!f.status.visible && f.log.edits === 0) {
                if (mode === 'cancel') return 'discarded';
                throw Error();
            }
            if (f.status.command === 'moteshift.insert') {
                if (mode !== 'stage' || f.log.edits !== 0) throw Error();
                await f.invoke('insert');
                await f.invoke('insert');
                if (f.text() !== '开头🌲不要改 Git 0.05\n第二行🌱尾巴' || f.log.edits !== 1) throw Error();
                await f.invoke('undo');
                if (f.log.edits !== 2 || f.text() !== f.original) throw Error();
                return 'inserted-once-and-undone';
            }
            await pause(10);
        }
        throw Error();
    } finally {
        f.dispose();
    }
}

check(process.argv[2]).then(result => process.stdout.write(result + '\n')).catch(() => {
    process.stderr.write('Synthetic editor bridge failed\n');
    process.exitCode = 1;
});
