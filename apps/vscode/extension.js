'use strict';
const api = require('vscode');
const { create } = require('./controller');

let receiver;
exports.activate = context => {
    receiver = create(api);
    context.subscriptions.push(receiver);
};
exports.deactivate = () => receiver?.dispose();
