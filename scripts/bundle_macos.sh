#!/bin/bash
# Builds an ad-hoc signed Porter.app; optionally takes the output bundle path.
set -euo pipefail

if [ "$(uname -s)" != Darwin ]; then
  echo "This task requires macOS." >&2
  exit 1
fi

cd "$(dirname "$0")/.."
executable=$(cargo build --locked --release --bin porter --message-format=json-render-diagnostics | python3 -c '
import json, sys
for line in sys.stdin:
    message = json.loads(line)
    if message.get("reason") == "compiler-artifact" and message.get("target", {}).get("name") == "porter" and message.get("executable"):
        print(message["executable"])
')
test -n "$executable"
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml)
# Spotlight skips .noindex directories, so only the installed copy shows up in searches.
bundle="${1:-$(dirname "$(dirname "$executable")")/macos.noindex/Porter.app}"
case "$bundle" in
  *.app) ;;
  *)
    echo "Bundle path must end in .app: $bundle" >&2
    exit 1
    ;;
esac

rm -rf "$bundle"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
install -m 0755 "$executable" "$bundle/Contents/MacOS/porter"
cp assets/porter.icns "$bundle/Contents/Resources/porter.icns"
cat > "$bundle/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
<key>CFBundleExecutable</key><string>porter</string>
<key>CFBundleIdentifier</key><string>dev.Porter.Porter</string>
<key>CFBundleName</key><string>Porter</string>
<key>CFBundleDisplayName</key><string>Porter</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$version</string>
<key>CFBundleIconFile</key><string>porter.icns</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
codesign --force --sign - "$bundle"
printf 'Created %s (%s, ad-hoc signed)\n' "$bundle" "$version"
