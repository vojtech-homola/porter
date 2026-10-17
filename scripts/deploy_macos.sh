#!/bin/bash
# Installs Porter.app to ~/Applications and registers it with Launch Services.
set -euo pipefail

if [ "$(uname -s)" != Darwin ]; then
  echo "This task requires macOS." >&2
  exit 1
fi

cd "$(dirname "$0")/.."
destination="$HOME/Applications/Porter.app"
lsregister=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister

mkdir -p "$HOME/Applications"
staging=$(mktemp -d "$HOME/Applications/.porter-deploy.XXXXXXXX")
trap 'rm -rf "$staging"' EXIT
# Keep the staging bundle outside target/ so Spotlight finds only the installed copy.
bash scripts/bundle_macos.sh "$staging/Porter.app"

status=0
pgrep -f "^$destination/Contents/MacOS/porter([[:space:]]|$)" >/dev/null || status=$?
case "$status" in
  0)
    echo "Porter is running from $destination. Quit it through the tray menu and deploy again." >&2
    exit 1
    ;;
  1) ;;
  *)
    echo "Cannot check whether the installed Porter is running." >&2
    exit "$status"
    ;;
esac

rm -rf "$destination"
mv "$staging/Porter.app" "$destination"
"$lsregister" -f "$destination"
printf 'Installed %s\n' "$destination"
