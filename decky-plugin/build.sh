#!/bin/sh
# Build and zip the plugin as "Route Switcher.zip".
set -e
cd "$(dirname "$0")"
npm install
npm run build
rm -rf out && mkdir -p "out/Route Switcher"
cp -r dist main.py plugin.json package.json py_modules "out/Route Switcher/"
cp LICENSE "out/Route Switcher/" 2>/dev/null || true
(cd out && zip -r "../Route Switcher.zip" "Route Switcher")
