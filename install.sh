#!/usr/bin/env bash
# Install the latest signed release, or verify a local package without installing.
set -euo pipefail

fail() { echo "$*" >&2; exit 1; }

cleanup() {
  if [[ -e "$work/previous" ]]; then
    echo "Previous installation preserved in $work/previous." >&2
  else
    rm -rf -- "$work"
  fi
}

mac_version() {
  plutil -extract CFBundleShortVersionString raw -o - "$1/Contents/Info.plist"
}

link_commands() {
  local bin="$HOME/.local/bin" exe="$HOME/Applications/Porter.app/Contents/MacOS/porter" name
  [[ -x $exe ]] || fail "Missing executable at $exe."
  mkdir -p "$bin"
  for name in porter porterupdate; do
    if [[ ! -e $bin/$name && ! -L $bin/$name ]]; then
      ln -s "$exe" "$bin/$name"
    elif [[ ! $bin/$name -ef $exe ]]; then
      echo "Keeping existing $bin/$name. Run '$exe' update directly." >&2
    fi
  done
  case ":$PATH:" in
    *":$bin:"*) ;;
    *) echo 'Add ~/.local/bin to your PATH to run porterupdate from any directory.' ;;
  esac
}

install_app() {
  local dest="$HOME/Applications/Porter.app" current
  if [[ -e $dest ]]; then
    current=$(mac_version "$dest")
    [[ $current =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "Cannot identify installed version at $dest."
    if awk -v old="$current" -v new="$version" 'BEGIN {
      split(old, a, "[.]"); split(new, b, "[.]")
      for (i=1; i<=3; i++) if (a[i]+0 != b[i]+0) exit !(a[i]+0 > b[i]+0)
      exit 1
    }'; then
      fail "Keeping newer Porter $current (latest release is $version)."
    fi
    if lsof -t "$dest/Contents/MacOS/porter" >/dev/null; then
      fail "Quit Porter through the tray menu and retry."
    fi
  fi
  cp "$work/Porter.app/Contents/MacOS/porter" "$work/porter-updater"
  "$work/porter-updater" --install
  link_commands
  echo "Installed Porter $version at $dest."
}

main() {
  releases=https://github.com/vojtech-homola/porter/releases
  signer='porter ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFETZme25Xw3V5ymjx/SWsMlaVB2SsQmPjtqMF8qFmZI'
  if [[ ${1:-} == --link-commands ]]; then
    link_commands
    return
  fi
  [[ $(uname -s)-$(uname -m) == Darwin-arm64 ]] || fail "Porter requires native Apple Silicon macOS."
  if [[ $# == 3 && $1 == --check ]]; then
    version=$2
    assets=$(cd "$3" && pwd)
    parent=$assets
  elif [[ $# == 0 ]]; then
    latest=$(curl -fsSIL --proto '=https' -o /dev/null -w '%{url_effective}' "$releases/latest")
    version=${latest##*/}
    parent="$HOME/Applications"
  else
    fail "Usage: install.sh [--check VERSION DIRECTORY]"
  fi
  [[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "No stable release found."
  archive=porter-$version-macos-arm64.zip
  mkdir -p "$parent"
  work=$(mktemp -d "$parent/.porter-update-XXXXXXXX")
  trap cleanup EXIT
  if [[ $# == 0 ]]; then
    echo "Downloading Porter $version for Apple Silicon..."
    assets=$work
    for name in SHA256SUMS SHA256SUMS.ssh "$archive"; do
      curl -fsSL --proto '=https' "$releases/download/$version/$name" -o "$work/$name"
    done
  fi
  echo "$signer" > "$work/signers"
  ssh-keygen -Y verify -f "$work/signers" -I porter -n porter-release \
    -s "$assets/SHA256SUMS.ssh" < "$assets/SHA256SUMS" || fail "Release signature verification failed."
  digest=$(shasum -a 256 < "$assets/$archive")
  grep -Fxq "${digest%% *}  $archive" "$assets/SHA256SUMS" || fail "Checksum mismatch for $archive."
  ditto -x -k "$assets/$archive" "$work"
  codesign --verify --strict "$work/Porter.app"
  [[ $(mac_version "$work/Porter.app") == "$version" ]] || fail "Unexpected bundle version."
  if [[ $# == 0 ]]; then
    install_app
  else
    [[ $(lipo -archs "$work/Porter.app/Contents/MacOS/porter") == arm64 ]] || fail "Expected an ARM64 app."
  fi
}

main "$@" </dev/null
