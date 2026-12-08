#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
for tool in cargo node npm tauri-driver WebKitWebDriver python3 systemctl xprop; do
  command -v "$tool" >/dev/null 2>&1 || { echo "Missing native prerequisite: $tool" >&2; exit 1; }
done

cd "$root"
python3 tools/devdeck_verify/task-010-native.py
