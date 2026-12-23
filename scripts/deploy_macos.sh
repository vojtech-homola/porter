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
cleanup() {
  if [[ -e "$staging/previous" ]]; then
    echo "Previous installation preserved in $staging/previous." >&2
  else
    rm -rf "$staging"
  fi
}
trap cleanup EXIT
# Keep the staging bundle outside target/ so Spotlight finds only the installed copy.
bash scripts/bundle_macos.sh "$staging/Porter.app"

# Look up the executable itself, including launches via the terminal symlink.
status=1
if [[ -f "$destination/Contents/MacOS/porter" ]]; then
  status=0
  lsof -t "$destination/Contents/MacOS/porter" >/dev/null || status=$?
fi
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

codesign --verify --strict "$staging/Porter.app"
if [[ -e "$destination" ]]; then
  mv "$destination" "$staging/previous"
fi
if ! mv "$staging/Porter.app" "$destination" || ! "$lsregister" -f "$destination"; then
  if [[ -e "$destination" ]]; then mv "$destination" "$staging/Porter.app"; fi
  if [[ -e "$staging/previous" ]]; then mv "$staging/previous" "$destination"; fi
  echo "Deployment failed." >&2
  exit 1
fi
rm -rf "$staging/previous"
bash install.sh --link-commands
printf 'Installed %s\n' "$destination"
