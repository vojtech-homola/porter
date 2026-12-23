#!/usr/bin/env bash
# Run each platform's installer against its real package without starting Porter.
set -euo pipefail
version=$1
platform=$2
archive="porter-$version-$platform.zip"
work=$(mktemp -d target/check-package.XXXXXXXX)
trap 'rm -rf "$work"' EXIT
cp "target/dist/$archive" "$work/"
case "$platform" in
  windows-x64) installer=install.ps1 ;;
  *) installer=install.sh ;;
esac
ssh-keygen -q -t ed25519 -N '' -f "$work/key"
key=$(awk '{print $2}' "$work/key.pub")
sed "s|porter ssh-ed25519 [A-Za-z0-9+/=]*|porter ssh-ed25519 $key|" "$installer" > "$work/$installer"
(
  cd "$work"
  if [[ $platform == macos-* ]]; then
    digest=$(shasum -a 256 "$archive")
  else
    digest=$(sha256sum -b "$archive")
  fi
  # Git Bash can mark binary inputs with '*'. Match the Ubuntu release manifest.
  printf '%s  %s\n' "${digest%% *}" "$archive" > SHA256SUMS
  ssh-keygen -Y sign -f key -n porter-release < SHA256SUMS > SHA256SUMS.ssh
)

check() {
  if [[ $platform == windows-x64 ]]; then
    powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$work/install.ps1" -CheckDirectory "$work" -Version "$version"
  else
    bash "$work/install.sh" --check "$version" "$work"
  fi
}

check
if [[ $platform == windows-x64 ]]; then
  # Test the signed file redirect in both Windows PowerShell and PowerShell 7.
  pwsh.exe -NoProfile -ExecutionPolicy Bypass -File "$work/install.ps1" -CheckDirectory "$work" -Version "$version"
fi
echo "Checking that the installer rejects a damaged ZIP..."
printf 'damaged' >> "$work/$archive"
if check > "$work/log" 2>&1 || ! grep -qi 'checksum mismatch' "$work/log"; then
  cat "$work/log"; exit 1
fi
echo "Checking that the installer rejects an unsigned change..."
echo changed >> "$work/SHA256SUMS"
if check > "$work/log" 2>&1 || ! grep -qi 'signature verification failed' "$work/log"; then
  cat "$work/log"; exit 1
fi
