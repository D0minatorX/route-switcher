// GNOME Shell UI bridge only. Measurement, formatting and settings live in Rust.
import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import St from 'gi://St';
import Shell from 'gi://Shell';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const BUS = 'local.routeswitcher.App';
const PATH = '/local/routeswitcher/Speed';
const IFACE = 'local.routeswitcher.Speed';

export default class RouteSwitcherSpeed extends Extension {
    enable() {
        this._cancel = new Gio.Cancellable();
        // The panel is loaded at login independently of the GTK application.
        // Start its Rust sampler without presenting a window.
        try {
            const desktop = Gio.DesktopAppInfo.new(`${BUS}.desktop`);
            const command = desktop?.get_commandline();
            if (command) {
                const [, argv] = GLib.shell_parse_argv(command);
                Gio.Subprocess.new([...argv.filter(arg => !/^%[fFuUdDnNickvm]$/.test(arg)), '--background'], Gio.SubprocessFlags.NONE);
            }
        } catch (e) {
            console.error(`Route Switcher startup: ${e.message}`);
        }
        this._button = new PanelMenu.Button(0.0, 'Route Switcher speed');
        const box = new St.BoxLayout({style_class: 'panel-status-menu-box'});
        this._icon = new St.Icon({icon_name: 'go-down-symbolic', style_class: 'system-status-icon'});
        this._label = new St.Label({text: '—', y_align: Clutter.ActorAlign.CENTER});
        // Inherit the panel's own foreground, hover background and font.
        this._label.set_style('min-width: 5.2em;');
        box.add_child(this._icon);
        box.add_child(this._label);
        this._button.add_child(box);
        this._button.menu.addAction('Download', () => this._call('SetDirection', new GLib.Variant('(s)', ['download'])));
        this._button.menu.addAction('Upload', () => this._call('SetDirection', new GLib.Variant('(s)', ['upload'])));
        this._button.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        this._button.menu.addAction('Open Route Switcher', () => this._open());
        this._button.menu.addAction('Quit Route Switcher', () => this._call('Quit'));
        Main.panel.addToStatusArea(this.uuid, this._button, 0, 'right');
        Gio.DBusProxy.new_for_bus(Gio.BusType.SESSION,
            Gio.DBusProxyFlags.DO_NOT_AUTO_START, null, BUS, PATH, IFACE,
            this._cancel, (_source, result) => {
                if (!this._button) return;
                try {
                    this._proxy = Gio.DBusProxy.new_for_bus_finish(result);
                    this._changed = this._proxy.connect('g-properties-changed', () => this._sync());
                    this._owner = this._proxy.connect('notify::g-name-owner', () => this._attach());
                    this._attach();
                } catch (e) {
                    if (!this._cancel?.is_cancelled()) console.error(`Route Switcher: ${e.message}`);
                }
            });
    }

    _call(method, args = null) {
        this._proxy?.call(method, args, Gio.DBusCallFlags.NONE, 3000, this._cancel,
            (proxy, result) => {
                try { proxy.call_finish(result); }
                catch (e) { if (!this._cancel?.is_cancelled()) console.debug(`Route Switcher: ${e.message}`); }
                finally { if (method === 'AttachPanel') this._attaching = false; }
            });
    }

    _attach() {
        this._attaching = false;
        this._sync();
    }

    _sync() {
        if (!this._button) return;
        const connected = Boolean(this._proxy?.g_name_owner);
        const value = name => this._proxy?.get_cached_property(name)?.deep_unpack();
        // The app acquires its bus name before its GTK window/monitor is ready.
        // Retry on subsequent Rust updates if attachment raced object creation.
        if (connected && !value('PanelConnected') && !this._attaching) {
            this._attaching = true;
            this._call('AttachPanel');
        }
        this._label.text = connected ? (value('Label') ?? '—') : '—';
        const upload = value('Direction') === 'upload';
        this._icon.icon_name = 'network-transmit-receive-symbolic';
        this._button.accessible_name = connected
            ? `Route Switcher ${upload ? 'upload' : 'download'}: ${this._label.text}. Open app.`
            : 'Open Route Switcher to start the speed monitor';
    }

    _open() {
        // Shell activation carries a valid Wayland user-interaction timestamp,
        // including when the app window has been closed to the panel.
        const app = Shell.AppSystem.get_default().lookup_app(`${BUS}.desktop`);
        if (app) {
            app.activate();
            return;
        }
        if (this._proxy?.g_name_owner) {
            this._call('Activate');
            // Shell activation gives Wayland a valid user-interaction timestamp.
            const windows = global.get_window_actors().map(actor => actor.meta_window);
            const window = windows.find(w => w.get_gtk_application_id() === BUS);
            if (window) Main.activateWindow(window);
        } else {
            Gio.DesktopAppInfo.new(`${BUS}.desktop`)?.launch([], global.create_app_launch_context(0, -1));
        }
    }

    disable() {
        if (this._proxy) {
            if (this._changed) this._proxy.disconnect(this._changed);
            if (this._owner) this._proxy.disconnect(this._owner);
            if (this._proxy.g_name_owner) {
                // Do not share the cancellable that is about to be cancelled.
                this._proxy.call('DetachPanel', null, Gio.DBusCallFlags.NONE, 3000, null,
                    (proxy, result) => { try { proxy.call_finish(result); } catch { /* app may have exited */ } });
            }
        }
        this._cancel?.cancel();
        this._button?.destroy();
        this._button = this._proxy = this._cancel = null;
        this._changed = this._owner = 0;
    }
}
