#!/usr/bin/env python3
"""Standalone offline source-contract and desktop Rust checks for TASK-010."""

import json
from pathlib import Path
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parents[2]


def require(condition: bool, message: str) -> None:
    if not condition:
        raise RuntimeError(message)


def verify_source_contract() -> None:
    host = (ROOT / "apps/desktop/src-tauri/src/main.rs").read_text()
    api = (ROOT / "apps/desktop/src/terminal-api.ts").read_text()
    desktop = ROOT / "apps/desktop/src-tauri"
    capability = json.loads((desktop / "capabilities/main.json").read_text())
    config = json.loads((desktop / "tauri.conf.json").read_text())
    manifest = tomllib.loads((desktop / "permissions/workspace.toml").read_text())
    require("app.rename(&id, &name).await" in host, "Rename IPC must await durable rename")
    require("app.history_page(after.as_ref()).await" in host, "History IPC must use paged app-core API")
    require("terminal_history" in host and "historyPage" in api, "History IPC contracts must match")
    require("output.offset" in host and "output.finished" in host and "&output.bytes" in host,
            "Rust terminal encoder must serialize offset, finished flag, and bytes")
    require("getBigUint64(0, true)" in api and "finished > 1" in api,
            "TypeScript decoder must validate the little-endian frame")
    require("api.prevent_exit()" in host and "finish_shutdown(&app.state::<Core>()).await" in host
            and "app.shutdown().await" in host and "app.close().await" in host,
            "Window close must await shutdown and persistence reconciliation")
    require(config["app"]["security"]["capabilities"] == ["main"]
            and capability["windows"] == ["main"]
            and not capability.get("webviews") and not capability.get("remote")
            and capability["permissions"] == ["allow-workspace"],
            "The main capability must grant only local application permissions to main")
    handler = host.split("tauri::generate_handler![", 1)[1].split("]", 1)[0]
    commands = {command.strip() for command in handler.split(",") if command.strip()}
    require({command for permission in manifest["permission"]
             for command in permission["commands"]["allow"]} == commands,
            "The application permission must match the registered commands")


def run(command: list[str], cwd: Path) -> None:
    subprocess.run(command, cwd=cwd, check=True)


def pass_line() -> str:
    # This verifier does not run the frontend suite: its host copy has no node_modules.
    # The runner's standard frontend gate runs `npm run build` and Playwright with the
    # runner's offline dependencies. The live WebView scenario is task-010-native.sh.
    return ("TASK-010 PASS (frontend build and Playwright tests not run here; "
            "covered by the runner frontend gate)")


if __name__ == "__main__":
    verify_source_contract()
    run(["cargo", "test", "--offline", "--locked", "-p", "devdeck-desktop"], ROOT)
    print(pass_line())
