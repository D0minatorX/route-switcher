import fs from 'node:fs';
import vm from 'node:vm';
import assert from 'node:assert/strict';
const actions = new Map();
const widget = class { constructor() { this.menu = {addAction: (name, fn) => actions.set(name, fn), addMenuItem() {}}; } add_child() {} set_style() {} };
const sandbox = {
 Extension: class {}, Clutter: {ActorAlign: {CENTER: 0}},
 Gio: {Cancellable: class {}, DesktopAppInfo: {new: () => null}, BusType: {}, DBusProxyFlags: {}, DBusProxy: {new_for_bus() {}}},
 GLib: {Variant: class {constructor(type, value) {this.type=type;this.value=value;}}},
 PanelMenu: {Button: widget}, PopupMenu: {PopupSeparatorMenuItem: widget},
 St: {BoxLayout: widget, Icon: widget, Label: widget},
 Main: {panel: {addToStatusArea() {}}}, console,
};
let source = fs.readFileSync('resources/gnome/routeswitcher@local/extension.js', 'utf8').replace(/^import .*;\n/gm, '').replace('export default class RouteSwitcherSpeed', 'globalThis.TestExtension = class RouteSwitcherSpeed');
vm.runInNewContext(source, sandbox);
const extension = new sandbox.TestExtension();
extension.enable();
const calls = [];
extension._call = (...args) => calls.push(args);
extension._open = () => calls.push(['open']);
for (const name of ['Download', 'Upload', 'Open Route Switcher', 'Quit Route Switcher']) {
 assert.ok(actions.has(name)); actions.get(name)();
}
assert.equal(calls[0][0], 'SetDirection'); assert.equal(calls[0][1].value[0], 'download');
assert.equal(calls[1][1].value[0], 'upload');
assert.equal(calls[2][0], 'open'); assert.equal(calls[3][0], 'Quit');
console.log('Tray menu action wiring passed.');
