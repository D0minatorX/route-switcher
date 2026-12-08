#!/usr/bin/env python3
"""Exercise real single-instance startup on a private bus and an X11 display.
Run: DISPLAY=:0 python3 tests/background-startup.py dist/route-switcher
Requires dbus-run-session, gdbus and xdotool. No network settings are changed.
"""
import os
import pathlib
import subprocess
import sys
import time

binary = str(pathlib.Path(sys.argv[1]).resolve())
if '--private-bus' not in sys.argv:
    env = dict(os.environ, GDK_BACKEND='x11', GTK_A11Y='none')
    raise SystemExit(subprocess.call(
        ['dbus-run-session', '--', sys.executable, __file__, binary, '--private-bus'], env=env))


def visible(pid):
    result = subprocess.run(['xdotool', 'search', '--onlyvisible', '--pid', str(pid)],
                            capture_output=True, text=True)
    assert result.returncode in (0, 1), result.stderr
    return bool(result.stdout.strip())


app = subprocess.Popen([binary, '--background'])
try:
    for _ in range(100):
        assert app.poll() is None, 'Background process exited'
        ready = subprocess.run([
            'gdbus', 'introspect', '--session', '--dest', 'local.routeswitcher.App',
            '--object-path', '/local/routeswitcher/Speed'], capture_output=True, text=True)
        if 'AttachPanel' in ready.stdout:
            break
        time.sleep(0.1)
    else:
        raise AssertionError('Monitor did not become ready')
    assert not visible(app.pid), 'Initial background launch showed a window'
    subprocess.run([binary, '--background'], check=True, timeout=5)
    time.sleep(0.5)
    assert not visible(app.pid), 'Repeated background launch showed a window'
    # The temporary caller disappears after attaching, exercising the same
    # owner-loss path used when GNOME reloads or disconnects its panel.
    subprocess.run([
        'gdbus', 'call', '--session', '--dest', 'local.routeswitcher.App',
        '--object-path', '/local/routeswitcher/Speed',
        '--method', 'local.routeswitcher.Speed.AttachPanel'], check=True, timeout=5)
    time.sleep(0.5)
    assert not visible(app.pid), 'Panel owner disappearing showed a window'
    subprocess.run([binary], check=True, timeout=5)
    for _ in range(50):
        if visible(app.pid):
            break
        time.sleep(0.1)
    else:
        raise AssertionError('Explicit launch did not open a window')
    print('PASS: background starts and panel disconnect stay hidden; explicit launch opens the window')
finally:
    app.terminate()
    app.wait(timeout=5)
