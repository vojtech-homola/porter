#!/bin/bash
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

destination="${1:-$HOME/.local/bin}"
mkdir -p "$destination"
staged=$(mktemp "$destination/.porter.XXXXXXXX")
trap 'rm -f "$staged"' EXIT
install -m 0755 "$executable" "$staged"
mv -f "$staged" "$destination/porter"
