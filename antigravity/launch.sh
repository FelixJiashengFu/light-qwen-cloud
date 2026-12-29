#!/bin/sh
set -eu

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PLUGIN_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

if [ -x "$PLUGIN_ROOT/bin/light-qwen-mcp" ]; then
  exec "$PLUGIN_ROOT/bin/light-qwen-mcp" "$@"
elif [ -x "$PLUGIN_ROOT/target/release/light-qwen-mcp" ]; then
  exec "$PLUGIN_ROOT/target/release/light-qwen-mcp" "$@"
elif [ -x "$PLUGIN_ROOT/target/debug/light-qwen-mcp" ]; then
  exec "$PLUGIN_ROOT/target/debug/light-qwen-mcp" "$@"
elif command -v light-qwen-mcp >/dev/null 2>&1; then
  exec light-qwen-mcp "$@"
else
  echo "light-qwen-mcp binary not found under $PLUGIN_ROOT/bin or target/" >&2
  exit 1
fi
