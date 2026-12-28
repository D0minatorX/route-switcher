#!/bin/sh
# Build and zip the plugin as out/route-switcher-decky-<version>.zip (no `zip` binary needed).
set -e
cd "$(dirname "$0")"
npm install
npm run build
rm -rf out && mkdir -p "out/Route Switcher"
cp -r dist main.py plugin.json package.json py_modules "out/Route Switcher/"
cp LICENSE "out/Route Switcher/" 2>/dev/null || true
VERSION=$(python3 -c 'import json;print(json.load(open("package.json"))["version"])')
python3 - "$VERSION" <<'PY'
import os, sys, zipfile
version = sys.argv[1]
out = f"out/route-switcher-decky-{version}.zip"
skip_dirs = {"node_modules", "__pycache__"}
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
    for root, dirs, files in os.walk("out/Route Switcher"):
        dirs[:] = [d for d in dirs if d not in skip_dirs]
        for f in sorted(files):
            if f.endswith((".map", ".pyc")):
                continue
            p = os.path.join(root, f)
            z.write(p, os.path.relpath(p, "out"))
print(out)
PY
