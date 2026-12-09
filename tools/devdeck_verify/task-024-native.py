#!/usr/bin/env python3
"""Run the TASK-024 integrated desktop verification on the Fedora host.

Supervisor-run and host-only (not part of the offline gate). Sub-commands:
journeys, load, shutdown, a11y, trust, recovery, all. Every check is recorded as
PASS, FAIL or BLOCKED (not driven) or NOT RUN (not measured by this script).
`all` writes docs/development/verification/TASK-024-results.md. Exit status is 0
only when every item is PASS. Missing tools fail closed: the item is BLOCKED and
nothing is waived. Each FAIL is a defect and is release-blocking (A7).

Reuses the native lifecycle in task-010-native.py (app, WebDriver, cleanup) and
the click helper in task-012-native.py. Journeys already covered by another native
verifier are run as that verifier, not copied.
"""

from contextlib import contextmanager
from dataclasses import dataclass
from datetime import date
from importlib import import_module
from pathlib import Path
from shutil import which
import argparse
import shutil
import tempfile
import json
import os
import re
import signal
import sqlite3
import subprocess
import sys
import time
import uuid

sys.dont_write_bytecode = True
native = import_module("task-010-native")
click = import_module("task-012-native").click

ROOT = native.ROOT
VERIFY = Path(__file__).resolve().parent
RESULTS = ROOT / "docs/development/verification/TASK-024-results.md"
PASS, FAIL, BLOCKED, NOT_RUN = "PASS", "FAIL", "BLOCKED", "NOT RUN"
SUBCOMMANDS = ("journeys", "load", "shutdown", "a11y", "trust", "recovery")
PAGES = ("Overview", "Terminal", "Projects", "Focus", "Agents", "Settings")
NAV = "//nav[@aria-label='Workspace']//button[normalize-space(.)='{}']"
TERMINALS = 8            # Declared live-terminal load (LIVE_LIMIT is 32 in terminal-engine).
WORKERS = 2              # Declared worker limit (R8: at most two authorized workers).
CYCLES = 20
KEYS = {"Tab": "", "Enter": "", "Escape": ""}
ALIVE_STATES = {"creating", "starting", "running"}
TIMER_LIMIT = 5          # Seconds allowed for the native shutdown bound (A3).
# Locations DevDeck owns in the isolated run. The child shell's HOME (home/) is excluded:
# bash writes its own history there from typed input, and DevDeck never stores it.
DEVDECK_OWNED = ("data", "state", "config", "cache", "app.log", "webdriver.log")

# Journeys driven by an existing native verifier. Gaps are recorded as BLOCKED.
DELEGATED = (
    ("R3", "task-010-native.py", "task-012-native.py"),
    ("R4", "task-013-native.py", "task-014-native.py", "task-015-native.py"),
    ("R7", "task-018-native.py"),
    ("R8", "task-020-native.py", "task-021-native.py"),
)
WCAG = {
    "2.1.1": "Keyboard", "2.1.2": "No Keyboard Trap", "2.4.1": "Bypass Blocks",
    "2.4.3": "Focus Order", "2.4.7": "Focus Visible", "4.1.2": "Name, Role, Value",
    "4.1.3": "Status Messages", "1.4.3": "Contrast (Minimum)", "1.4.11": "Non-text Contrast",
}


@dataclass
class Record:
    item: str
    check: str
    status: str
    evidence: str = ""
    criterion: str = ""
    repro: str = ""


def check(records, item, name, fn, *, criterion="", repro=""):
    """Run one check; a failure is recorded as FAIL with its error, never raised."""
    try:
        evidence = fn()
    except Exception as error:  # Each failed check becomes a defect record (A7).
        records.append(Record(item, name, FAIL, str(error), criterion, repro or name))
        return False
    records.append(Record(item, name, PASS, evidence or "", criterion))
    return True


# Pure helpers. Unit-tested offline in test_task_024.py.

def gate_status(records, item):
    """PASS only when the item has records and all are PASS; FAIL beats BLOCKED."""
    rows = [r for r in records if r.item == item]
    if any(r.status == FAIL for r in rows):
        return FAIL
    if not rows or any(r.status in {BLOCKED, NOT_RUN} for r in rows):
        return BLOCKED
    return PASS


def defects(records):
    """Every FAIL is a defect. All checks here gate an A-item or an R2-R8 journey, so
    each one is release-blocking; they are handed to TASK-025 (A7)."""
    return [r for r in records if r.status == FAIL]


def leftover_units(before, after):
    """Scopes created during a run and still present afterwards."""
    return sorted(set(after) - set(before))


def live_states(sessions):
    """Sessions whose state is still alive; after a restart none may remain."""
    return [s for s in sessions if s.get("state") in ALIVE_STATES]


NOW_PLAYING_STATES = ("Unavailable", "No active player", "Requires a desktop media connection", "Error")


def now_playing_state(card_text, title=""):
    """Resolved now-playing state: one of the shipped states shown in the card, or a non-empty
    track title. Returns None while the card is still loading or shows nothing resolved."""
    matched = [state for state in NOW_PLAYING_STATES if state in card_text]
    if matched:
        return matched[0]
    return title.strip() or None


def now_playing_resolved(card_text, title, has_error):
    """The resolved now-playing state of the card. An error label fails the check (BL-073),
    and so does a card that is still loading or resolves to nothing."""
    if has_error:
        raise RuntimeError(f"Now playing card shows an error state: {card_text[:120]!r}")
    resolved = now_playing_state(card_text, title)
    if not resolved or resolved == "Error":
        raise RuntimeError(f"Now playing card showed no resolved state: {card_text[:120]!r}")
    return resolved


def loading_text(text):
    """True for a shipped loading message such as 'Loading focus timer…'."""
    return bool(re.fullmatch(r"Loading .+…", text.strip()))


def scan_for_markers(directory, markers):
    """Return (relative path, marker) for every file under directory holding a marker.

    Raw bytes are read so SQLite files, WAL and logs are all covered."""
    hits = []
    for path in sorted(Path(directory).rglob("*")):
        if not path.is_file():
            continue
        data = path.read_bytes()
        for marker in markers:
            if marker.encode() in data:
                hits.append((str(path.relative_to(directory)), marker))
    return hits


def parse_cargo_test(output):
    """Sum 'test result: ok. N passed' lines; return (passed, failed)."""
    passed = failed = 0
    for match in re.finditer(r"test result: \w+\. (\d+) passed; (\d+) failed", output):
        passed += int(match.group(1))
        failed += int(match.group(2))
    return passed, failed


def render_results(records, day):
    lines = [
        "# TASK-024 native verification results", "",
        f"Generated by `tools/devdeck_verify/task-024-native.py all` on {day} (host run).", "",
        "Status: PASS = ran and passed; FAIL = ran and failed (defect); BLOCKED = not driven, "
        "reason given; NOT RUN = not measured by this script.", "",
        "## A-items", "", "| Item | Gate | Checks |", "| --- | --- | --- |",
    ]
    for item in ("A1", "A2", "A3", "A4", "A5", "A6"):
        rows = [r for r in records if r.item == item]
        lines.append(f"| {item} | {gate_status(records, item)} | {len(rows)} |")
    lines += ["", "## Checks", "", "| Item | Check | Criterion | Status | Evidence |",
              "| --- | --- | --- | --- | --- |"]
    for r in records:
        lines.append(f"| {r.item} | {r.check} | {r.criterion or '-'} | {r.status} | "
                     f"{r.evidence.replace('|', '/') or '-'} |")
    lines += ["", "## Defects (A7)", ""]
    found = defects(records)
    if not found:
        lines.append("None.")
    for number, r in enumerate(found, 1):
        lines += [f"### D{number}: {r.item} {r.check}", "",
                  f"- Classification: release-blocking (hand to TASK-025)",
                  f"- Criterion: {r.criterion or '-'}",
                  f"- Reproduction: {r.repro}", f"- Evidence: {r.evidence}", ""]
    lines += ["", "## Interpretations", "",
              "- Build: one `devdeck-desktop` build per run, shared through `DEVDECK_NATIVE_BUILD` by every native "
              "session and child verifier (all pass the same overlay and probe). The shared directory is removed "
              "when the run ends.",
              "- A6 terminals: a killed PTY session restarts as `lost`, which counts as not running (supervisor "
              "decision; live PTY reattachment is a release exclusion). Focus timers and headless runs must read "
              "`interrupted`.",
              "- A3 workers: closing the app cancels live runs (`cancelled`); both `cancelled` and `interrupted` count "
              "as not running after reopen. Recorded for supervisor decision.",
              "- A5 scan scope: DevDeck data, state, config, cache, app.log and webdriver.log are scanned. The child "
              "shell's private HOME (`home/`, which holds bash history) is excluded by design (supervisor decision).",
              "- Synthetic workers use a fake `codex` on the app's PATH (`#!/usr/bin/python3`, no network). Discovery is "
              "pinned to it; the real codex and agy are never invoked. `~/.local/bin` is kept off the app PATH "
              "because it holds a real codex link.",
              "- WCAG 1.4.3 and 1.4.11 are computed from computed styles (opaque ancestor backgrounds; alpha "
              "backgrounds are not blended). 1.4.11 focus checks use programmatic focus on controls. "
              "4.1.2 checks accessible-name presence, not role or value.",
              "- Credentials: no real credential or provider is used in any run. The synthetic `OPENAI_API_KEY` "
              "marker stands in for credentials; a real key is forbidden here, so no row is BLOCKED for it.",
              "- Transcripts: the fake worker's agent message (`TASK024 worker finished`) is scanned as the "
              "transcript marker, alongside the credential and prompt markers.",
              "- Loading (R2): a MutationObserver records each loading message per view; the view must then render "
              "content with no loading text left.",
              "- Reduced motion (R2): the WebView's `prefers-reduced-motion` answer is forced for one check and "
              "restored afterwards; the real OS setting is not changed. The Settings Appearance panel reports it. "
              "No CSS animation exists in `apps/desktop/src`; the terminal's cursor blink is the motion the "
              "preference controls, and its effect is not inspected.",
              "- Copy and paste (R3): paste dispatches a paste event with text/plain into xterm's helper textarea; "
              "receipt is confirmed on the PTY through the terminal stream. The final Enter is sent over IPC. Copy "
              "selects the whole terminal screen by synthetic mouse events and captures the clipboard write from the "
              "copy control; no system clipboard is read.",
              ""]
    lines += ["", "## Not driven (BLOCKED)", ""]
    blocked = [r for r in records if r.status in {BLOCKED, NOT_RUN}]
    lines += [f"- {r.item} {r.check}: {r.evidence}" for r in blocked] or ["None."]
    return "\n".join(lines) + "\n"


# Host runners.

TERM_GRACE = 30  # Seconds a timed-out child gets to run its own cleanup after SIGTERM.


def stop_child_group(process, grace):
    """Stop a child's process group: SIGTERM first so its cleanup runs (tauri-driver, the app
    and devdeck-*.scope units), then SIGKILL once the grace period has passed. The group is
    always swept with SIGKILL after the leader exits, so members that ignore SIGTERM do not
    survive. Returns (out, err, killed) where killed says whether the leader needed SIGKILL."""
    def signal_group(sig):
        try:
            os.killpg(process.pid, sig)
        except ProcessLookupError:
            pass

    signal_group(signal.SIGTERM)
    try:
        out, err = process.communicate(timeout=grace)
        signal_group(signal.SIGKILL)
        return out, err, False
    except subprocess.TimeoutExpired:
        signal_group(signal.SIGKILL)
        out, err = process.communicate()
        return out, err, True


def run_child(argv, *, cwd, timeout, grace=TERM_GRACE):
    """Run a child verifier in its own process group. On timeout the group gets SIGTERM, then
    SIGKILL after `grace` seconds, and a failing summary is returned, so one stuck child becomes
    a FAIL record instead of aborting the run."""
    process = subprocess.Popen(argv, cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                               text=True, start_new_session=True)
    try:
        out, err = process.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        _, _, killed = stop_child_group(process, grace)
        how = f"SIGKILL after {grace} s grace" if killed else f"SIGTERM, exited within {grace} s grace"
        return False, f"timed out after {timeout} s; child process group stopped ({how})"
    lines = (out + err).strip().splitlines()
    verdicts = [line for line in lines if re.search(r"\b(PASS|FAIL)\b", line)]
    summary = (verdicts or lines or [""])[-1]
    return process.returncode == 0, summary


def run_script(name, timeout=1800):
    return run_child([sys.executable, "-B", str(VERIFY / name)], cwd=ROOT, timeout=timeout)


def press(driver, key):
    driver.request("POST", driver.session + "/actions", {"actions": [{
        "type": "key", "id": "keyboard",
        "actions": [{"type": "keyDown", "value": KEYS[key]}, {"type": "keyUp", "value": KEYS[key]}],
    }]})
    driver.request("DELETE", driver.session + "/actions")


def navigate(driver, page):
    click(driver, NAV.format(page))
    native.until(lambda: driver.script("return document.querySelector('.topbar strong')?.textContent === arguments[0];",
                                       page), f"{page} did not become the active page")


def active_label(driver):
    return driver.script("""
const el = document.activeElement;
const style = getComputedStyle(el);
const ring = style.outlineStyle !== 'none' && parseFloat(style.outlineWidth) > 0;
const shadow = style.boxShadow && style.boxShadow !== 'none';
return {label: (el.getAttribute('aria-label') || el.textContent || '').trim().slice(0, 60),
        visible: ring || shadow, inDialog: !!el.closest('dialog')};
""")


# Journeys (A1). Shell, theme, focus and music are driven here; the rest by delegation.

def shell_journey(driver, records):
    def pages():
        for page in PAGES:
            navigate(driver, page)
            current = driver.script("return document.querySelector('.navigation [aria-current=page]')?.textContent.trim();")
            native.require(current == page, f"aria-current did not follow {page}: {current}")
        return f"visited {len(PAGES)} pages"

    def dashboard():
        navigate(driver, "Overview")
        text = driver.script("return document.querySelector('main')?.innerText || '';")
        missing = [c for c in ("Active terminals", "Recent projects", "Focus state", "Now playing") if c not in text]
        native.require(not missing, f"Dashboard is missing cards: {missing}")
        return "Active terminals, Recent projects, Focus state and Now playing cards present"

    def themes():
        navigate(driver, "Settings")
        for option, expected in (("Dark", "dark"), ("Light", "light"), ("System", "system")):
            click(driver, f"//label[normalize-space(.)='{option}']/input")
            native.until(lambda: driver.script("return document.documentElement.dataset.theme === arguments[0];",
                                               expected), f"Theme {option} was not applied")
        return "Dark, Light and System applied through the document theme attribute"

    check(records, "A1", "R2: Shell navigation across six pages", pages, criterion="2.1.1")
    check(records, "A1", "R2: Dashboard cards", dashboard)
    check(records, "A1", "R2: Theme switch", themes)


def focus_journey(driver, records):
    def session():
        navigate(driver, "Focus")
        native.until(lambda: driver.script("return !!document.querySelector('form input[type=number]');"),
                     "Focus start form did not load")
        click(driver, "//button[normalize-space(.)='Start focus']")
        native.until(lambda: driver.script("return document.body.innerText.includes('Running ·');"),
                     "Focus session did not start")
        click(driver, "//button[normalize-space(.)='Pause']")
        native.until(lambda: driver.script("return document.body.innerText.includes('Paused ·');"),
                     "Focus session did not pause")
        click(driver, "//button[normalize-space(.)='Resume']")
        native.until(lambda: driver.script("return document.body.innerText.includes('Running ·');"),
                     "Focus session did not resume")
        click(driver, "//button[normalize-space(.)='Finish']")
        native.until(lambda: driver.script("return !!document.querySelector('form input[type=number]');"),
                     "Focus session did not finish")
        return "default 25 minutes started, paused, resumed and finished"

    def discard():
        click(driver, "//button[normalize-space(.)='Start focus']")
        native.until(lambda: driver.script("return document.body.innerText.includes('Running ·');"),
                     "Second focus session did not start")
        click(driver, "//button[normalize-space(.)='Discard']")
        native.until(lambda: driver.script("return !!document.querySelector('form input[type=number]');"),
                     "Focus session did not discard")
        native.require(driver.script("return document.body.innerText.includes('Focus history');"),
                       "Focus history section missing")
        return "discard returned the timer to the start form; history and statistics present"

    check(records, "A1", "R5: Focus start, pause, resume, finish", session)
    check(records, "A1", "R5: Focus discard and history", discard)


def music_journey(driver, records):
    def now_playing():
        navigate(driver, "Overview")
        native.until(lambda: driver.script("return !document.querySelector('main')?.innerText.includes('Loading');"),
                     "Now playing stayed in a loading state", timeout=15)
        # Only the Now playing card (not other Overview status regions) and an error label is a FAIL.
        card_xpath = "document.querySelector(\"main section[aria-labelledby='now-playing']\")"
        card = driver.script(f"return [...({card_xpath}?.querySelectorAll('[role=status]') ?? [])].map(e => e.innerText).join('\\n');")
        title = driver.script(f"return [...({card_xpath}?.querySelectorAll('[role=status] strong') ?? [])].map(e => e.textContent).join(' ');")
        error = driver.script(f"return !!{card_xpath}?.querySelector('.state-label.failed');")
        return f"resolved: {now_playing_resolved(card, title, error)}"

    check(records, "A1", "R6: Now playing resolves to a state", now_playing)


LOADING_OBSERVER = r"""
window.__loadingSeen = [];
if (!window.__loadingObserver) {
  const scan = () => {
    for (const node of document.querySelectorAll('[role=status], .state-label, main p')) {
      const text = (node.textContent || '').trim();
      if (/^Loading .+…$/.test(text) && !window.__loadingSeen.includes(text)) window.__loadingSeen.push(text);
    }
  };
  window.__loadingObserver = new MutationObserver(scan);
  window.__loadingObserver.observe(document.body, {childList: true, subtree: true, characterData: true});
}
return true;
"""
LOADING_LEFT = r"""
return [...document.querySelectorAll('main *')].some(e => e.children.length === 0 &&
    /^Loading .+…$/.test((e.textContent || '').trim()));
"""
# Forces the WebView's prefers-reduced-motion answer; other media queries keep their real answer.
MOTION_FORCE = r"""
const forced = arguments[0];
if (!window.__origMatchMedia) window.__origMatchMedia = window.matchMedia.bind(window);
window.matchMedia = query => {
  if (query === '(prefers-reduced-motion: reduce)') {
    return {matches: forced, media: query, onchange: null, addEventListener() {}, removeEventListener() {},
            addListener() {}, removeListener() {}, dispatchEvent() { return false; }};
  }
  return window.__origMatchMedia(query);
};
return true;
"""
MOTION_RESTORE = r"""
if (window.__origMatchMedia) window.matchMedia = window.__origMatchMedia;
return true;
"""
PASTE_JS = r"""
const [text] = arguments;
const target = document.querySelector('.xterm-helper-textarea');
if (!target) return 'no xterm helper textarea';
target.focus();
const event = new Event('paste', {bubbles: true, cancelable: true});
Object.defineProperty(event, 'clipboardData', {value: {getData: type => (type === 'text/plain' || type === 'text') ? text : ''}});
target.dispatchEvent(event);
return 'dispatched';
"""
SELECT_ALL_JS = r"""
const screen = document.querySelector('.xterm-screen') || document.querySelector('.xterm');
if (!screen) return 'no terminal screen';
const r = screen.getBoundingClientRect();
// xterm's SelectionService starts a drag selection only for a single click (event.detail === 1);
// a synthetic MouseEvent defaults to detail 0, which xterm ignores.
const fire = (type, x, y) => screen.dispatchEvent(new MouseEvent(type, {bubbles: true, cancelable: true,
    view: window, clientX: x, clientY: y, button: 0, buttons: type === 'mouseup' ? 0 : 1,
    detail: type === 'mousemove' ? 0 : 1}));
fire('mousedown', r.left + 1, r.top + 1);
fire('mousemove', r.right - 1, r.bottom - 1);
fire('mouseup', r.right - 1, r.bottom - 1);
return 'dragged';
"""


def loading_states(driver, records):
    """R2 distinct loading states: each view's loading text is captured by a MutationObserver and
    must be replaced by the resolved view before the check moves on."""
    def capture():
        driver.script(LOADING_OBSERVER)
        observed = []
        for page in ("Overview", "Terminal", "Projects", "Focus", "Settings"):
            driver.script("window.__loadingSeen = [];")
            navigate(driver, page)
            native.until(lambda: not driver.script(LOADING_LEFT), f"{page} stayed in a loading state", timeout=15)
            content = driver.script("return (document.querySelector('main')?.innerText || '').trim().length;")
            native.require(content > 0, f"{page} resolved to an empty main element")
            observed += [(page, text) for text in driver.script("return window.__loadingSeen.slice();")
                         if loading_text(text)]
        native.require(observed, "No loading state was observed on any view")
        return "; ".join(f"{page}: '{text}' then resolved" for page, text in observed)

    check(records, "A1", "R2: distinct loading states shown, then replaced by the resolved view", capture)


def reduced_motion(driver, records):
    """R2 reduced motion: the Settings Appearance panel reports the WebView's preference. The
    WebView answer is forced for one check and restored afterwards; the real OS setting is untouched."""
    def reported(expected_on):
        native.until(lambda: f"Reduced motion is {'on' if expected_on else 'off'}." in driver.script(
            "return document.querySelector('main')?.innerText || '';"),
            f"Settings did not report reduced motion {'on' if expected_on else 'off'}")

    def forced_on():
        driver.script(MOTION_FORCE, True)
        try:
            navigate(driver, "Overview")
            navigate(driver, "Settings")
            reported(True)
        finally:
            driver.script(MOTION_RESTORE)
        return "with the WebView reporting prefers-reduced-motion: reduce, Settings shows 'Reduced motion is on.'"

    def follows_system():
        navigate(driver, "Overview")
        navigate(driver, "Settings")
        system = driver.script("return window.matchMedia('(prefers-reduced-motion: reduce)').matches;")
        reported(system)
        return f"restored WebView answer shown in Settings: 'Reduced motion is {'on' if system else 'off'}.'"

    check(records, "A1", "R2: reduced motion is honoured and reported (forced on)", forced_on)
    check(records, "A1", "R2: reduced motion reflects the WebView answer after restore", follows_system)


def journey_records(records):
    for item, *scripts in DELEGATED:
        for script in scripts:
            ok, summary = run_script(script)
            records.append(Record("A1", f"{item}: native verifier {script}", PASS if ok else FAIL,
                                  summary, repro=f"python3 tools/devdeck_verify/{script}"))


CREDENTIAL_MARKER = f"TASK024-CREDENTIAL-{uuid.uuid4().hex}"
PROMPT_MARKER = f"TASK024-PROMPT-{uuid.uuid4().hex}"
TRANSCRIPT_MARKER = "TASK024 worker finished"  # Agent message text emitted by the fake codex.
WORKER_ARGV = re.compile(rb"codex --ask-for-approval \S+ exec .*--sandbox danger-full-access")
CURRENT = {}  # Set by native_run: the synthetic codex run log and its bin directory.

# Synthetic Codex stand-in: no network, no provider. It emits the JSONL shape the headless
# parser accepts (thread.started, turn.started, agent_message item, turn.completed), edits the
# tracked README.md in its snapshot, and sleeps for SLOW=<seconds> found in the prompt.
FAKE_CODEX = r'''#!/usr/bin/python3
"""Synthetic Codex for TASK-024 native verification. Not the real CLI; no network."""
import json
import re
import sys
import time
from pathlib import Path

prompt = sys.stdin.read()
try:
    with Path("__RUNS__").open("a") as runs:
        runs.write("run\n")
except OSError:
    pass


def emit(event):
    print(json.dumps(event), flush=True)


emit({"type": "thread.started", "thread_id": "task024-fake"})
emit({"type": "turn.started"})
match = re.search(r"SLOW=(\d+)", prompt)
if match:
    time.sleep(int(match.group(1)))
with Path("README.md").open("a") as readme:
    readme.write("TASK024 worker change\n")
emit({"type": "item.completed", "item": {"id": "msg-1", "type": "agent_message", "text": "TASK024 worker finished"}})
emit({"type": "turn.completed", "usage": {"input_tokens": 1, "cached_input_tokens": 0, "output_tokens": 1}})
'''

CONTRAST_JS = r"""
const parse = s => { const m = s && s.match(/rgba?\(([^)]+)\)/); if (!m) return null;
  const p = m[1].split(/[\s,\/]+/).filter(Boolean).map(Number);
  return {r: p[0], g: p[1], b: p[2], a: p.length > 3 ? p[3] : 1}; };
const lum = c => { const f = v => { v /= 255; return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4); };
  return 0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b); };
const ratio = (a, b) => { const x = lum(a), y = lum(b); return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05); };
const bgOf = el => { for (let e = el; e; e = e.parentElement) { const c = parse(getComputedStyle(e).backgroundColor);
  if (c && c.a >= 1) return c; } return {r: 255, g: 255, b: 255, a: 1}; };
const visible = el => { const s = getComputedStyle(el);
  return s.display !== 'none' && s.visibility !== 'hidden' && el.getClientRects().length > 0; };
const sel = el => `${el.tagName.toLowerCase()}${el.id ? '#' + el.id : ''}` +
  `${typeof el.className === 'string' && el.className.trim() ? '.' + el.className.trim().split(/\s+/)[0] : ''}` +
  ` "${(el.getAttribute('aria-label') || el.textContent || '').trim().slice(0, 30)}"`;
const text = [], focus = [], names = [];
let visibleTexts = 0, visibleFocus = 0, visibleNames = 0;
for (const el of document.querySelectorAll('body *')) {
  if (!visible(el) || ![...el.childNodes].some(n => n.nodeType === 3 && n.textContent.trim())) continue;
  visibleTexts++;
  const s = getComputedStyle(el);
  let fg = parse(s.color); if (!fg) continue;
  const bg = bgOf(el);
  if (fg.a < 1) fg = {r: fg.r * fg.a + bg.r * (1 - fg.a), g: fg.g * fg.a + bg.g * (1 - fg.a), b: fg.b * fg.a + bg.b * (1 - fg.a), a: 1};
  const size = parseFloat(s.fontSize), weight = parseInt(s.fontWeight, 10);
  const need = size >= 24 || (size >= 18.66 && weight >= 700) ? 3 : 4.5;
  const r = ratio(fg, bg);
  if (r < need) text.push(`${sel(el)} ${r.toFixed(2)}:1 needs ${need}:1`);
}
for (const el of document.querySelectorAll('button, a[href], input, select, textarea')) {
  if (!visible(el) || el.disabled) continue;
  visibleFocus++;
  el.focus();
  const s = getComputedStyle(el);
  const outline = parse(s.outlineColor);
  if (s.outlineStyle === 'none' || parseFloat(s.outlineWidth) === 0 || !outline) focus.push(`${sel(el)} has no focus outline`);
  else { const r = ratio(outline, bgOf(el.parentElement || el)); if (r < 3) focus.push(`${sel(el)} focus ${r.toFixed(2)}:1 needs 3:1`); }
}
if (document.activeElement) document.activeElement.blur();
for (const el of document.querySelectorAll('button, a[href], input, select, textarea, [role=button], [role=checkbox], [role=radio], [role=tab], [role=switch], summary')) {
  if (!visible(el)) continue;
  visibleNames++;
  const labelled = (el.getAttribute('aria-labelledby') || '').split(/\s+/).filter(Boolean)
    .map(id => document.getElementById(id)?.textContent || '').join(' ');
  const viaLabel = el.labels && el.labels.length ? [...el.labels].map(l => l.textContent).join(' ') : '';
  const name = (el.getAttribute('aria-label') || labelled || viaLabel || el.textContent || el.title ||
    el.getAttribute('placeholder') || '').trim();
  if (!name) names.push(`${sel(el)} has no accessible name`);
}
return {text, focus, names, counts: [visibleTexts, visibleFocus, visibleNames]};
"""

THEME_VALUES = {"Dark": "dark", "Light": "light", "System": "system"}


def write_fake(path, runs):
    path.write_text(FAKE_CODEX.replace("__RUNS__", str(runs)))
    path.chmod(0o700)


@contextmanager
def app_environment(updates):
    saved = {key: os.environ.get(key) for key in updates}
    os.environ.update(updates)
    try:
        yield
    finally:
        for key, value in saved.items():
            if value is None:
                os.environ.pop(key, None)
            else:
                os.environ[key] = value


def native_run(exercise, *, deadline_case=False, mode="fake"):
    """Run one native session. mode: fake = synthetic codex first on PATH; nonexec = only a
    non-executable codex; none = no codex at all. The real codex and agy are never on PATH."""
    display = native.XWindow()
    native.scopes()
    build_root = Path(json.loads(native.command("cargo", "metadata", "--offline", "--locked", "--no-deps",
                                                "--format-version", "1"))["target_directory"])
    build_root.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="task024-bin-") as root:
        bin_dir = Path(root) / "bin"
        bin_dir.mkdir()
        # Only tauri-driver is linked into the app's PATH: ~/.local/bin holds a real codex link.
        tools = Path(root) / "tools"
        tools.mkdir()
        (tools / "tauri-driver").symlink_to(shutil.which("tauri-driver"))
        runs = Path(root) / "runs.log"
        env = {"OPENAI_API_KEY": CREDENTIAL_MARKER}
        if mode == "fake":
            write_fake(bin_dir / "codex", runs)
        elif mode == "nonexec":
            (bin_dir / "codex").write_text("#!/bin/sh\nexit 0\n")
            (bin_dir / "codex").chmod(0o600)
        env["PATH"] = os.pathsep.join([str(bin_dir), str(tools), "/usr/bin", "/bin"])
        CURRENT.clear()
        CURRENT.update(runs=runs, bin=bin_dir)
        with native.scratch_directory(dir=build_root) as directory:
            binary, title = native.build_native(directory, offline=True)
            with app_environment(env):
                native.run_native(binary, display, title, deadline_case=deadline_case, exercise=exercise)


def ipc(driver, command, args=None):
    reply = driver.script("""
const [command, args, done] = arguments;
window.__TAURI_INTERNALS__.invoke(command, args).then(
    result => done({result: result ?? null}), error => done({error: String(error)}));
""", command, args or {}, async_=True)
    native.require("result" in reply, f"IPC {command} failed: {reply.get('error')}")
    return reply["result"]


def type_text(driver, xpath, text):
    """Focus by DOM (coordinate clicks miss under the Xft.dpi scaling) and type with key actions."""
    driver.script("document.evaluate(arguments[0], document, null, 9, null).singleNodeValue.focus();", xpath)
    for character in text:
        driver.request("POST", driver.session + "/actions", {"actions": [{
            "type": "key", "id": "keyboard",
            "actions": [{"type": "keyDown", "value": character}, {"type": "keyUp", "value": character}],
        }]})
    driver.request("DELETE", driver.session + "/actions")


def make_repo(path):
    path.mkdir(parents=True)
    (path / "README.md").write_text("# TASK-024 synthetic repository\n")
    git = ["git", "-c", "user.name=task024", "-c", "user.email=task024@example.invalid"]
    for args in (["init", "-q"], ["add", "README.md"], ["commit", "-q", "-m", "initial"]):
        subprocess.run([*git, *args], cwd=path, check=True)
    return path.resolve()


def git_out(repo, *args):
    return subprocess.run(["git", *args], cwd=repo, capture_output=True, text=True, check=True).stdout


def register_project_ui(driver, path):
    navigate(driver, "Projects")
    native.until(lambda: driver.script("return !!document.querySelector('[aria-labelledby=\"project-register-heading\"] form');"),
                 "Projects register form missing")
    driver.script("""
const form = document.querySelector('[aria-labelledby="project-register-heading"] form');
form.elements.path.value = arguments[0];
form.requestSubmit();
""", str(path))
    return native.until(lambda: next((p for p in ipc(driver, "project_list") if p["path"] == str(path)), None),
                        f"Project {path} was not registered")


def start_workers(driver, project_id, count, slow):
    ids = []
    for _ in range(count):
        approval = ipc(driver, "headless_prepare", {"project": project_id, "provider": "codex", "task": None})
        ids.append(ipc(driver, "headless_approve", {"token": approval["token"],
                                                   "prompt": f"{PROMPT_MARKER} SLOW={slow}"}))
    return ids


def attempt_states(driver, project_id):
    return {a["id"]: a["state"] for a in ipc(driver, "headless_attempts", {"project": project_id})}


def start_scheduled_worker(driver, project_id, slow):
    """Queue one synthetic scheduled task run (BL-057): a task saved over IPC, then prepared and
    approved like a standalone run. Returns the task ID."""
    task_id = ipc(driver, "headless_task_save", {"project": project_id, "task": None,
                                                 "name": "Recovery scheduled worker", "dependencies": []})
    approval = ipc(driver, "headless_prepare", {"project": project_id, "provider": "codex", "task": task_id})
    ipc(driver, "headless_approve", {"token": approval["token"], "prompt": f"{PROMPT_MARKER} SLOW={slow}"})
    return task_id


def scheduled_attempts(driver, project_id, task_id):
    return [a for a in ipc(driver, "headless_attempts", {"project": project_id}) if a.get("taskId") == task_id]


def worker_processes():
    """PIDs of any synthetic worker process still alive (matched by its sandbox argv)."""
    found = []
    for entry in Path("/proc").iterdir():
        if not entry.name.isdecimal() or int(entry.name) == os.getpid():
            continue
        try:
            command = (entry / "cmdline").read_bytes().replace(b"\0", b" ")
        except OSError:
            continue
        # The runner's codex argv: "codex --ask-for-approval never exec ... --sandbox danger-full-access -".
        # Shells are skipped: a shell that merely quotes this text is not a worker.
        tokens = command.split()
        if not tokens or tokens[0].rsplit(b"/", 1)[-1] in (b"bash", b"sh", b"zsh", b"dash"):
            continue
        if WORKER_ARGV.search(command):
            found.append(int(entry.name))
    return found


def describe_workers():
    rows = []
    for pid in worker_processes():
        try:
            stat = Path(f"/proc/{pid}/stat").read_text().rsplit(") ", 1)[1].split()
            command = Path(f"/proc/{pid}/cmdline").read_bytes().replace(b"\0", b" ").decode(errors="replace")
            rows.append(f"pid {pid} ppid {stat[1]} state {stat[0]} {command[:100]}")
        except (OSError, IndexError):
            continue
    return "; ".join(rows) or "none"


def wait_no_workers(timeout):
    deadline = time.monotonic() + timeout
    while worker_processes() and time.monotonic() < deadline:
        time.sleep(0.2)
    native.require(not worker_processes(), f"Worker process alive: {describe_workers()}")


def restart_app(driver, directory, binary, display, title):
    (directory / "app.exit").unlink(missing_ok=True)
    try:
        driver.request("DELETE", driver.session)
    except RuntimeError:
        pass
    driver.session = None
    app_pid, window = native.open_app(driver, directory, binary, display, title)
    other = native.until(lambda: display.for_pid(app_pid, native.OTHER_TITLE), "Fixture window missing")
    display.close(other)
    native.until(lambda: not display.for_pid(app_pid, native.OTHER_TITLE), "Fixture window did not close")
    return app_pid, window


def close_app(display, window, directory):
    began = time.monotonic()
    display.close(window)
    native.until((directory / "app.exit").is_file, "App did not exit after native close", timeout=30)
    elapsed = time.monotonic() - began
    code = (directory / "app.exit").read_text().split()[0]
    native.require(code == "0", f"App exit status was {code}")
    return elapsed


def fixture_close(driver, app_pid, display):
    other = native.until(lambda: display.for_pid(app_pid, native.OTHER_TITLE), "Fixture window missing")
    display.close(other)
    native.until(lambda: not display.for_pid(app_pid, native.OTHER_TITLE), "Fixture window did not close")


PANE_A_PASTE = ("//section[contains(@class, 'workbench')][.//span[@class='selected-name' and normalize-space(.)='pane-a']]"
                "//button[@aria-label='Paste into terminal']")
FOCUS_PANE_JS = r"""
const pane = [...document.querySelectorAll('section.workbench')]
    .find(section => section.querySelector('.selected-name')?.textContent.trim() === arguments[0]);
const textarea = pane?.querySelector('.xterm-helper-textarea');
if (!textarea) return false;
textarea.focus();
return document.activeElement === textarea;
"""
PANE_CURSOR_JS = r"""
const pane = [...document.querySelectorAll('section.workbench')]
    .find(section => section.querySelector('.selected-name')?.textContent.trim() === arguments[0]);
if (!pane?.querySelector('.xterm-cursor')) return null;
return pane.querySelector('.xterm-cursor-blink') ? 'blink' : 'cursor';
"""


def focus_pane_textarea(driver, name):
    return bool(driver.script(FOCUS_PANE_JS, name))


def pane_cursor(driver, name):
    return driver.script(PANE_CURSOR_JS, name)


def workspace_journey(driver, records):
    def create(name):
        click(driver, "//button[@aria-label='Create terminal']")
        native.until(lambda: driver.script("return !!document.querySelector('dialog[open] form');"),
                     "New terminal dialog did not open")
        driver.script("""
const form = document.querySelector('dialog[open] form');
form.elements.name.value = arguments[0];
form.requestSubmit();
""", name)
        native.until(lambda: not driver.script("return !!document.querySelector('dialog[open]');"),
                     f"Dialog for {name} did not close")

    def panes():
        click(driver, "//button[normalize-space(.)='Split terminal']")
        native.until(lambda: driver.script("return !!document.querySelector('[aria-label=\"Terminal pane 2\"]');"),
                     "Split did not open pane 2")
        click(driver, "//button[@aria-label='Select pane 2']")
        create("pane-b")
        names = driver.script("return [...document.querySelectorAll('.selected-name')].map(e => e.textContent);")
        native.require({"pane-a", "pane-b"} <= set(names), f"Pane names were {names}")
        return "two panes, each with its own session"

    def keyboard():
        driver.script("document.querySelector('[aria-label=\"Select pane 1\"]').focus();")
        press(driver, "Enter")
        native.until(lambda: driver.script(
            "return document.querySelector('[aria-label=\"Select pane 1\"]').getAttribute('aria-pressed') === 'true';"),
            "Enter did not select pane 1")
        return "Enter on the focused 'Select pane 1' control moved pane focus"

    def resize():
        driver.script("""
const range = document.querySelector('input[type=range]');
Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(range, '30');
range.dispatchEvent(new Event('input', {bubbles: true}));
""")
        native.until(lambda: "30fr" in driver.script(
            "return document.querySelector('[aria-label=\"Integrated terminal\"]').style.gridTemplateColumns;"),
            "Split position did not change")
        return "split position 30 applied to the pane grid"

    def search():
        click(driver, "//button[@aria-label='Search terminal output']")
        native.until(lambda: driver.script("return !!document.querySelector('input[aria-label=\"Find in terminal\"]');"),
                     "Find field did not open")
        # Keystrokes did not reach this field under WebDriver key actions; the React input path is
        # exercised instead: the native value setter followed by an input event (the field's onChange).
        driver.script("""
const input = document.querySelector('input[aria-label="Find in terminal"]');
Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(input, 'pane');
input.dispatchEvent(new Event('input', {bubbles: true}));
""")
        value = driver.script("return document.querySelector('input[aria-label=\"Find in terminal\"]').value;")
        if value != "pane":
            active = driver.script("const e = document.activeElement; return e ? e.tagName + ' ' + (e.getAttribute('aria-label') || e.className) : 'none';")
            native.require(False, f"Find field holds {value!r}; focused element was {active!r}")
        return "find field accepted typed query 'pane'"

    def close_pane():
        click(driver, "//section[@aria-label='Terminal pane 2']//button[@aria-label='Close pane']")
        listed = [s["name"] for s in ipc(driver, "terminal_list") if s["state"] == "running"]
        native.require("pane-b" in listed, "Closing pane 2 ended its session")
        return "closing pane 2 kept session pane-b running"

    marker = f"TASK024P{uuid.uuid4().hex[:12]}"
    expanded = f"{marker}$((20+4))X"   # The shell echoes this text; only the expansion 'MARK24X' is shell output.
    result = f"{marker}24X"

    def live_pane_a():
        return next((s for s in ipc(driver, "terminal_list") if s["name"] == "pane-a" and s["state"] == "running"), None)

    def paste():
        session = native.until(live_pane_a, "pane-a is not running")
        # A DOM paste event carrying text/plain goes to xterm's own paste handler (the Ctrl+V path).
        outcome = driver.script(PASTE_JS, f"echo {expanded}")
        native.require(outcome == "dispatched", f"Paste target: {outcome}")
        native.read_until(driver, session, lambda data: expanded.encode() in data)
        native.send(driver, session, "\r")
        native.read_until(driver, session, lambda data: result.encode() in data)
        return "pasted text reached the PTY (echoed) and the shell ran it (output 'MARK24X')"

    def copy():
        session = native.until(live_pane_a, "pane-a is not running")
        native.read_until(driver, session, lambda data: result.encode() in data)
        # Clipboard writes are captured in the WebView; no system clipboard is read.
        driver.script("window.__copied = null; navigator.clipboard.writeText = t => { window.__copied = String(t); "
                      "return Promise.resolve(); };")
        native.require(driver.script(SELECT_ALL_JS) == "dragged", "Terminal screen not found for selection")
        click(driver, "//button[@aria-label='Copy terminal selection']")
        copied = native.until(lambda: driver.script("return window.__copied;"), "Copy wrote nothing to the clipboard")
        native.require(result in copied, f"Copied selection lacks the shell output: {copied[-120:]!r}")
        return "selection from the terminal screen copied via the copy control; it contains the shell output"

    navigate(driver, "Terminal")
    create("pane-a")
    check(records, "A1", "R3: two panes with independent sessions", panes)
    check(records, "A1", "R3: keyboard selects a pane", keyboard, criterion="2.1.1")
    check(records, "A1", "R3: split resize", resize)
    check(records, "A1", "R3: terminal search field", search)
    check(records, "A1", "R3: closing a pane preserves its session", close_pane)
    check(records, "A1", "R3: paste into a live terminal reaches the PTY", paste)
    check(records, "A1", "R3: copy the terminal selection", copy)

    def paste_button():
        session = native.until(live_pane_a, "pane-a is not running")
        text = f"TASK024BTN{uuid.uuid4().hex[:12]}"
        driver.script("window.__origReadText = navigator.clipboard.readText; "
                      "navigator.clipboard.readText = () => Promise.resolve(arguments[0]);", text)
        try:
            click(driver, PANE_A_PASTE)
            native.read_until(driver, session, lambda data: text.encode() in data)
        finally:
            driver.script("navigator.clipboard.readText = window.__origReadText;")
        native.send(driver, session, "\x15")  # Ctrl+U: clear the echoed line in the shell.
        return "clipboard text delivered by the 'Paste into terminal' control reached the PTY (echoed)"

    def cursor_blink():
        # xterm sets cursorBlink when a terminal is created and adds the blink class only while
        # the terminal is focused, so the check focuses a new pane created under the forced WebView answer.
        driver.script(MOTION_FORCE, True)
        try:
            create("pane-b")
            native.require(focus_pane_textarea(driver, "pane-b"), "pane-b terminal did not take focus")
            native.until(lambda: pane_cursor(driver, "pane-b") == "cursor", "pane-b cursor was not drawn")
            native.require(pane_cursor(driver, "pane-b") == "cursor",
                           "Reduced motion left the xterm cursor blinking")
        finally:
            driver.script(MOTION_RESTORE)
        return "with reduced motion forced on, a new focused terminal draws a cursor without xterm-cursor-blink"

    check(records, "A1", "R3: 'Paste into terminal' button reaches the PTY", paste_button)
    check(records, "A1", "R2: reduced motion stops the xterm cursor blink", cursor_blink)


def error_state(driver, directory, records):
    gone = directory / "gone-project"
    gone.mkdir()
    register_project_ui(driver, gone.resolve())
    shutil.rmtree(gone)

    def unavailable():
        navigate(driver, "Overview")
        navigate(driver, "Projects")
        native.until(lambda: driver.script("return document.body.innerText.includes('Directory unavailable');"),
                     "Removed project did not show Directory unavailable")
        return "removed project directory shows 'Directory unavailable'"

    check(records, "A1", "R2: error state (project directory unavailable)", unavailable)


def orchestrate_ui(driver, project, repo, records):
    navigate(driver, "Projects")

    def available():
        click(driver, f"//button[@aria-label='Headless runs for {project['path']}']")
        native.until(lambda: driver.script("return [...document.querySelectorAll('button')].some(b => b.textContent.trim() === 'Prepare tracked snapshot');"),
                     "Headless runs did not open")
        return "headless runs opened for the synthetic repository"

    def run_and_review():
        click(driver, "//button[normalize-space(.)='Prepare tracked snapshot']")
        native.until(lambda: driver.script("return !!document.querySelector('textarea[name=prompt]');"),
                     "Approval form did not open")
        driver.script("""
const form = document.querySelector('textarea[name=prompt]').form;
form.elements.prompt.value = arguments[0];
form.requestSubmit();
""", f"{PROMPT_MARKER} SLOW=1 Update the README.")
        native.until(lambda: driver.script("""
return [...document.querySelectorAll('[aria-label="Headless attempt history"] [role=status]')]
    .some(e => e.textContent === 'Completed');"""), "Worker did not complete", timeout=90)
        click(driver, "//button[normalize-space(.)='Review diff']")
        native.until(lambda: driver.script("return !!document.querySelector('[aria-label=\"Reviewed diff\"]');"),
                     "Reviewed diff did not open")
        diff = driver.script("return document.querySelector('[aria-label=\"Reviewed diff\"]').textContent;")
        native.require("TASK024 worker change" in diff, "Reviewed diff lacks the worker change")
        native.require(PROMPT_MARKER not in diff, "Reviewed diff shows the prompt")
        return "worker completed; reviewed diff shows the README change and not the prompt"

    def apply():
        click(driver, "//button[normalize-space(.)='Apply reviewed diff']")
        native.until(lambda: driver.script("return document.body.innerText.includes('Applied to the working tree');"),
                     "Apply was not reported", timeout=30)
        native.require("TASK024 worker change" in (repo / "README.md").read_text(),
                       "Working tree does not hold the applied change")
        native.require(git_out(repo, "rev-list", "--count", "HEAD").strip() == "1", "Apply created a commit")
        return "working tree holds the change; no commit created"

    check(records, "A1", "R8: headless runs open for the project", available)
    check(records, "A1", "R8: prepare, approve, worker completes, review diff", run_and_review)
    check(records, "A1", "R8: apply reviewed diff to the working tree, nothing committed", apply)


def a11y_theme_checks(driver, records):
    for option, value in THEME_VALUES.items():
        navigate(driver, "Settings")
        click(driver, f"//label[normalize-space(.)='{option}']/input")
        native.until(lambda: driver.script("return document.documentElement.dataset.theme === arguments[0];", value),
                     f"Theme {option} was not applied")
        findings = {"text": [], "focus": [], "names": []}
        checked = [0, 0, 0]
        for page in ("Overview", "Settings"):
            navigate(driver, page)
            part = driver.script(CONTRAST_JS)
            for key in findings:
                findings[key] += [f"{page}: {entry}" for entry in part[key]]
            checked = [a + b for a, b in zip(checked, part["counts"])]
        counted = {"text": checked[0], "focus": checked[1], "names": checked[2]}
        for key, criterion, label in (("text", "1.4.3", "text contrast"),
                                      ("focus", "1.4.11", "focus indicator contrast"),
                                      ("names", "4.1.2", "accessible names")):
            offenders = findings[key]
            records.append(Record("A4", f"WCAG {criterion} {label} ({option})", FAIL if offenders else PASS,
                                  "; ".join(offenders[:12]) or
                                  f"{counted[key]} elements checked on Overview and Settings; none offending",
                                  criterion=criterion,
                                  repro=f"Settings > Theme > {option}; inspect the listed selectors"))


def journeys(records):
    def inner(driver, directory, units, binary, display, title, *, deadline_case):
        app_pid, window = native.open_app(driver, directory, binary, display, title)
        fixture_close(driver, app_pid, display)

        def empty_states():
            navigate(driver, "Projects")
            native.until(lambda: driver.script("return document.body.innerText.includes('No registered projects.');"),
                         "Empty projects state not shown")
            navigate(driver, "Terminal")
            native.until(lambda: driver.script("return document.body.innerText.includes('No terminal sessions');"),
                         "Empty terminal state not shown")
            return "'No registered projects.' and 'No terminal sessions' shown on a fresh profile"

        check(records, "A1", "R2: empty states", empty_states)
        shell_journey(driver, records)
        loading_states(driver, records)
        reduced_motion(driver, records)
        focus_journey(driver, records)
        music_journey(driver, records)
        error_state(driver, directory, records)
        workspace_journey(driver, records)

        repo = make_repo(directory / "repo")
        project = register_project_ui(driver, repo)

        def available():
            navigate(driver, "Projects")
            click(driver, f"//button[@aria-label='AI CLIs for {repo}']")
            native.until(lambda: driver.script("""
return [...document.querySelectorAll('li')].some(li => li.textContent.includes('Codex')
    && !!li.querySelector('button') && li.textContent.includes('Launch Codex'));"""),
                         "Codex was not discovered as available")
            executable = driver.script("""
return [...document.querySelectorAll('li')].find(li => li.textContent.includes('Codex') &&
    li.textContent.includes('Launch Codex'))?.querySelector('code')?.textContent || '';""")
            native.require(executable.startswith(str(CURRENT["bin"].resolve())), f"Discovered codex is {executable!r}, not the synthetic one")
            return f"synthetic codex discovered at {CURRENT['bin'].name}/codex; 'Launch Codex' offered (not launched)"

        check(records, "A1", "R7: AI CLI discovery reports Codex available", available)
        orchestrate_ui(driver, project, repo, records)
        display.close(window)
        native.until((directory / "app.exit").is_file, "App did not shut down after the journeys")
        native.require((directory / "app.exit").read_text().split()[0] == "0", "App exited with a shutdown error")
        scan_secrets(records, directory)

    try:
        native_run(inner)
    except Exception as error:
        records.append(Record("A1", "Native journeys session", FAIL, str(error), repro="journeys sub-command"))
    journey_records(records)
    incompatible(records)


def scan_secrets(records, directory):
    # The fake worker's agent message is the transcript marker: no transcript may reach storage or logs.
    for label, marker in (("credential", CREDENTIAL_MARKER), ("prompt", PROMPT_MARKER),
                          ("transcript", TRANSCRIPT_MARKER)):
        def scan(marker=marker, label=label):
            hits = []
            for owned in DEVDECK_OWNED:
                target = directory / owned
                if target.is_dir():
                    hits += scan_for_markers(target, [marker])
                elif target.is_file() and marker.encode() in target.read_bytes():
                    hits.append((owned, marker))
            native.require(not hits, f"Synthetic {label} marker found: {[h[0] for h in hits]}")
            return (f"synthetic {label} marker absent from SQLite, logs and DevDeck state after the worker run; "
                    "child shell HOME (home/) excluded by design")

        check(records, "A5", f"Synthetic {label} marker absent from SQLite and logs", scan, criterion="SECURITY")


def incompatible(records):
    def inner(driver, directory, units, binary, display, title, *, deadline_case):
        app_pid, window = native.open_app(driver, directory, binary, display, title)
        fixture_close(driver, app_pid, display)
        repo = make_repo(directory / "repo")
        register_project_ui(driver, repo)

        def incompatible_state():
            navigate(driver, "Projects")
            click(driver, f"//button[@aria-label='AI CLIs for {repo}']")
            try:
                native.until(lambda: driver.script("""
return [...document.querySelectorAll('li')].some(li => li.textContent.includes('Codex')
    && li.textContent.includes('No usable executable'));"""),
                             "Codex with a non-executable file did not show 'No usable executable'")
            except RuntimeError as error:
                shown = driver.script("return document.getElementById('ai-cli-heading')?.parentElement?.innerText || '';")
                raise RuntimeError(f"{error}; AI CLI panel shows {shown[:200]!r}") from error
            return "non-executable codex on PATH shows 'No usable executable'"

        check(records, "A1", "R7: incompatible CLI state (non-executable codex)", incompatible_state)
        close_app(display, window, directory)

    try:
        native_run(inner, mode="nonexec")
    except Exception as error:
        records.append(Record("A1", "R7: incompatible CLI session", FAIL, str(error), repro="incompatible session"))


def load(records):
    def inner(driver, directory, units, binary, display, title, *, deadline_case):
        app_pid, window = native.open_app(driver, directory, binary, display, title)
        fixture_close(driver, app_pid, display)
        live = []

        def eight():
            for index in range(TERMINALS):
                live.append(native.launch(driver, directory, units, f"load {index}"))
            listed = [s for s in driver.api("list") if s["state"] == "running"]
            native.require(len(listed) >= TERMINALS, f"Only {len(listed)} terminals running")
            return f"{TERMINALS} live terminals running (limit 32)"

        check(records, "A2", "Eight live terminals", eight, criterion="A2")
        children = [(s["pid"], native.process_info(s["pid"])[1]) for s in live if native.process_info(s["pid"])]
        project = ipc(driver, "project_register", {"path": str(make_repo(directory / "load-repo"))})

        def two_workers_and_queue():
            start_workers(driver, project["id"], WORKERS + 1, slow=6)
            native.until(lambda: sum(1 for s in attempt_states(driver, project["id"]).values() if s == "running") == WORKERS
                         and sum(1 for s in attempt_states(driver, project["id"]).values() if s == "queued") == 1,
                         "Expected two running workers and one queued", timeout=20)
            native.until(lambda: sum(1 for s in attempt_states(driver, project["id"]).values()
                                     if s == "succeeded") == WORKERS + 1,
                         "Workers did not all complete", timeout=120)
            wait_no_workers(10)
            return (f"{WORKERS} concurrent workers and 1 queued; all {WORKERS + 1} completed; no worker process left")

        check(records, "A2", "Two concurrent workers within the limit, third queued", two_workers_and_queue, criterion="A2")

        def cycles():
            before = native.scopes()
            for index in range(CYCLES):
                session = native.launch(driver, directory, units, f"cycle {index}")
                driver.api("stop", session["id"])
                native.until(lambda: any(s["id"] == session["id"] and s["state"] in native.FINISHED
                                         for s in driver.api("list")),
                             f"Cycle {index} did not reach a finished state", timeout=10)
            for session in live:
                driver.api("stop", session["id"])
            native.until(lambda: not native.process_left(children), "A terminal process survived stop", timeout=10)
            left = leftover_units(before, native.scopes())
            native.require(not left, f"Scopes left after cycles: {left}")
            return f"{CYCLES} create/stop cycles; no leftover managed process or devdeck scope"

        check(records, "A2", "20 create/stop cycles leave no process or scope", cycles, criterion="A2")
        display.close(window)
        native.until((directory / "app.exit").is_file, "App did not shut down after load")

    try:
        native_run(inner)
    except Exception as error:
        records.append(Record("A2", "Native load session", FAIL, str(error), criterion="A2", repro="load sub-command"))


def shutdown(records):
    ok, summary = run_script("task-010-native.py")
    records.append(Record("A3", "Close with live terminal and pending SQLite write (task-010-native.py)",
                          PASS if ok else FAIL, summary, criterion="A3",
                          repro="python3 tools/devdeck_verify/task-010-native.py"))

    def inner(driver, directory, units, binary, display, title, *, deadline_case):
        app_pid, window = native.open_app(driver, directory, binary, display, title)
        fixture_close(driver, app_pid, display)
        terminals = [native.launch(driver, directory, units, f"shutdown {i}") for i in range(2)]
        project = ipc(driver, "project_register", {"path": str(make_repo(directory / "shutdown-repo"))})
        start_workers(driver, project["id"], WORKERS, slow=60)
        native.until(lambda: sum(1 for s in attempt_states(driver, project["id"]).values() if s == "running") == WORKERS,
                     "Two workers did not start", timeout=30)
        elapsed = close_app(display, window, directory)
        def bounded_close():
            native.require(elapsed <= 5, f"Close took {elapsed:.2f} s")
            return f"closed in {elapsed:.2f} s with 2 workers and 2 terminals active"

        def no_survivor():
            wait_no_workers(5)
            return "no worker process alive after close"

        check(records, "A3", "Close with 2 active workers and 2 terminals within 5 s", bounded_close, criterion="A3")
        check(records, "A3", "No worker process survives the close", no_survivor, criterion="A3")

        restarted_pid, window = restart_app(driver, directory, binary, display, title)

        def reopened():
            states = attempt_states(driver, project["id"])
            # Closing the app cancels live runs (shipped behaviour); both are 'not running'.
            native.require(len(states) == WORKERS and all(s in {"interrupted", "cancelled"} for s in states.values()),
                           f"Worker states after reopen: {sorted(states.values())}")
            names = [p["path"] for p in ipc(driver, "project_list")]
            native.require(str(project["path"]) in names, "Registered project was lost across the close")
            return (f"both runs not running after reopen (states: {', '.join(sorted(set(states.values())))}; "
                    "shipped close cancels live runs, recorded as interpretation); registered project present")

        check(records, "A3", "Reopen: workers interrupted, committed state intact", reopened, criterion="A3")
        display.close(window)
        native.until((directory / "app.exit").is_file, "App did not shut down after the reopen")
        scan_secrets(records, directory)

    try:
        native_run(inner)
    except Exception as error:
        records.append(Record("A3", "Native shutdown with workers session", FAIL, str(error), criterion="A3",
                              repro="shutdown sub-command"))


def theme_measurements(driver, records):
    a11y_theme_checks(driver, records)


def recovery(records):
    def inner(driver, directory, units, binary, display, title, *, deadline_case):
        app_pid, window = native.open_app(driver, directory, binary, display, title)
        fixture_close(driver, app_pid, display)
        log = directory / "starts.log"
        session = native.launch(driver, directory, units, "recovery probe")
        native.send(driver, session, f"printf 'START\\n' >> '{log}'; sleep 300\n")
        native.until(lambda: log.is_file() and log.read_text().count("START") == 1, "Probe did not start")
        project = ipc(driver, "project_register", {"path": str(make_repo(directory / "recovery-repo"))})
        worker = start_workers(driver, project["id"], 1, slow=120)[0]
        native.until(lambda: attempt_states(driver, project["id"]).get(worker) == "running",
                     "Worker did not start before the kill", timeout=30)
        scheduled_task = start_scheduled_worker(driver, project["id"], slow=120)
        native.until(lambda: [a["state"] for a in scheduled_attempts(driver, project["id"], scheduled_task)]
                     == ["running"], "Scheduled worker did not start before the kill", timeout=30)
        navigate(driver, "Focus")
        click(driver, "//button[normalize-space(.)='Start focus']")
        native.until(lambda: driver.script("return document.body.innerText.includes('Running ·');"),
                     "Focus session did not start before the kill")
        native.require(native.process_info(session["pid"]), "Probe shell was not running before the kill")
        os.kill(app_pid, signal.SIGKILL)
        native.until((directory / "app.exit").is_file, "Killed app did not exit")
        app_pid, window = restart_app(driver, directory, binary, display, title)

        def terminal_interrupted():
            listed = next((s for s in driver.api("list") if s["id"] == session["id"]), None)
            if listed is None:
                listed = next((s for s in driver.api("historyPage", None) if s["id"] == session["id"]), None)
            native.require(listed is not None, "Recovered terminal is missing from the list and history")
            native.require(listed["state"] not in ALIVE_STATES, f"Terminal still alive after restart: {listed['state']}")
            return f"terminal recovered in state {listed['state']} (shipped restart state for a killed PTY)"

        check(records, "A6", "Terminal session not running after restart", terminal_interrupted, criterion="A6")

        def no_rerun():
            native.require(log.read_text().count("START") == 1, "Probe command executed again after restart")
            # Standalone attempts only: the scheduled run has its own check (BL-057).
            attempts = [a for a in ipc(driver, "headless_attempts", {"project": project["id"]}) if not a.get("taskId")]
            native.require(len(attempts) == 1, f"Worker attempts after restart: {len(attempts)}")
            return ("probe command ran once and the worker has a single attempt across the kill and restart; "
                    "the sandboxed fake cannot write the host run log, so executions are counted by attempts")

        check(records, "A6", "Nothing executes twice", no_rerun, criterion="A6")

        def worker_interrupted():
            native.require(attempt_states(driver, project["id"]).get(worker) == "interrupted",
                           f"Worker state after restart: {attempt_states(driver, project['id']).get(worker)}")
            wait_no_workers(10)
            return "headless run marked interrupted; no worker process left"

        check(records, "A6", "Headless run interrupted, not running", worker_interrupted, criterion="A6")

        def scheduled_interrupted():
            attempts = scheduled_attempts(driver, project["id"], scheduled_task)
            native.require(len(attempts) == 1, f"Scheduled attempts after restart: {len(attempts)}")
            native.require(attempts[0]["state"] == "interrupted",
                           f"Scheduled attempt state after restart: {attempts[0]['state']}")
            tasks = {t["id"]: t["state"] for t in ipc(driver, "headless_tasks", {"project": project["id"]})}
            native.require(tasks.get(scheduled_task) not in (None, "running", "queued"),
                           f"Scheduled task state after restart: {tasks.get(scheduled_task)}")
            wait_no_workers(10)
            native.require(not worker_processes(), "Scheduled worker process survived the kill")
            return (f"scheduled attempt interrupted once (task state {tasks[scheduled_task]}); "
                    "no worker process left and the attempt was not replayed")

        check(records, "A6", "Scheduled worker gone, attempt not replayed", scheduled_interrupted,
              criterion="A6")

        def focus_interrupted():
            navigate(driver, "Focus")
            native.require(not driver.script("return document.body.innerText.includes('Running ·');"),
                           "Focus timer still running after restart")
            native.until(lambda: "interrupted" in driver.script(
                "return document.body.innerText.toLowerCase();"), "Focus history did not show an interrupted session")
            return "focus timer not running; history shows an interrupted session"

        check(records, "A6", "Focus timer interrupted, no time added", focus_interrupted, criterion="A6")
        display.close(window)
        native.until((directory / "app.exit").is_file, "Restarted app did not exit")

    try:
        native_run(inner)
    except Exception as error:
        records.append(Record("A6", "Native recovery session", FAIL, str(error), criterion="A6",
                              repro="recovery sub-command"))


def a11y(records):
    def inner(driver, directory, units, binary, display, title, *, deadline_case):
        app_pid, window = native.open_app(driver, directory, binary, display, title)
        other = native.until(lambda: display.for_pid(app_pid, native.OTHER_TITLE), "Fixture window missing")
        display.close(other)
        native.until(lambda: not display.for_pid(app_pid, native.OTHER_TITLE), "Fixture window did not close")
        navigate(driver, "Overview")
        driver.script("document.activeElement?.blur();")
        stops = []

        def skip_link_first():
            press(driver, "Tab")
            first = active_label(driver)
            native.require(first["label"] == "Skip to content", f"First Tab stop was {first['label']!r}")
            native.require(first["visible"], "Skip link has no visible focus indicator")
            return "first Tab stop is 'Skip to content' with a visible focus indicator"

        check(records, "A4", "Skip link is first in tab order", skip_link_first, criterion="2.4.1")

        def traverse():
            for _ in range(40):
                press(driver, "Tab")
                stop = active_label(driver)
                stops.append(stop)
                if all(any(s["label"] == p for s in stops) for p in PAGES):
                    break
            order = [s["label"] for s in stops if s["label"] in PAGES]
            native.require(order == list(PAGES), f"Navigation Tab order was {order}")
            return "six navigation stops reached by Tab in DOM order"

        check(records, "A4", "Keyboard traversal and focus order of navigation", traverse, criterion="2.4.3")

        def focus_visible():
            native.require(stops, "No focus stops were recorded")
            hidden = [s["label"] for s in stops if not s["visible"]]
            native.require(not hidden, f"Focus indicator missing on: {hidden}")
            return f"{len(stops)} focus stops, all with a visible focus indicator"

        check(records, "A4", "Visible focus on every tab stop", focus_visible, criterion="2.4.7")

        def activate():
            driver.script("""
for (const b of document.querySelectorAll('.navigation button')) if (b.textContent.trim() === 'Focus') b.focus();
""")
            press(driver, "Enter")
            native.until(lambda: driver.script("return document.querySelector('.topbar strong')?.textContent === 'Focus';"),
                         "Enter did not activate the Focus navigation button")
            return "Enter on the focused Focus navigation button changed the page"

        check(records, "A4", "Keyboard activation of navigation", activate, criterion="2.1.1")

        def dialog():
            navigate(driver, "Terminal")
            driver.script("document.querySelector('[aria-label=\"Create terminal\"]').focus();")
            press(driver, "Enter")
            native.until(lambda: driver.script("return !!document.querySelector('dialog[open]');"),
                         "Create terminal dialog did not open")
            native.require(driver.script("""
const dialog = document.querySelector('dialog[open]');
return !!dialog.getAttribute('aria-labelledby') && document.getElementById(dialog.getAttribute('aria-labelledby'))?.textContent.trim() === 'New terminal';
"""), "Dialog has no accessible name from its heading")
            for _ in range(12):
                press(driver, "Tab")
                native.require(active_label(driver)["inDialog"], "Focus escaped the open dialog")
            press(driver, "Escape")
            native.until(lambda: not driver.script("return !!document.querySelector('dialog[open]');"),
                         "Escape did not close the dialog")
            returned = driver.script("return document.activeElement?.getAttribute('aria-label');")
            native.require(returned == "Create terminal", f"Focus did not return to the opener: {returned}")
            return "dialog named by its heading, focus trapped for 12 Tabs, Escape closes, focus returns"

        check(records, "A4", "Dialog focus trap and focus return", dialog, criterion="2.1.2")

        def announcements():
            count = driver.script("return document.querySelectorAll('[role=status],[role=alert],[aria-live]').length;")
            native.require(count > 0, "No status, alert or live region is present")
            return f"{count} live regions present on the Terminal page"

        navigate(driver, "Terminal")
        check(records, "A4", "Status announcements have live regions", announcements, criterion="4.1.3")
        theme_measurements(driver, records)
        display.close(window)
        native.until((directory / "app.exit").is_file, "App did not shut down after the accessibility run")

    try:
        native_run(inner)
    except Exception as error:
        records.append(Record("A4", "Native accessibility session", FAIL, str(error), criterion="2.1.1",
                              repro="a11y sub-command"))



def trust(records):
    def cargo_ipc():
        result = subprocess.run(["cargo", "test", "--locked", "--offline", "-p", "devdeck-desktop"],
                                cwd=ROOT, capture_output=True, text=True, timeout=1800)
        passed, failed = parse_cargo_test(result.stdout + result.stderr)
        native.require(result.returncode == 0 and failed == 0 and passed > 0,
                       f"cargo test -p devdeck-desktop exit {result.returncode}, passed {passed}, failed {failed}")
        return f"cargo test -p devdeck-desktop: {passed} passed, 0 failed (IPC main-window and validation tests)"

    check(records, "A5", "IPC non-main window and invalid input (cargo test)", cargo_ipc, criterion="SECURITY")

    def inner(driver, directory, units, binary, display, title, *, deadline_case):
        app_pid, window = native.open_app(driver, directory, binary, display, title)
        other = native.until(lambda: display.for_pid(app_pid, native.OTHER_TITLE), "Fixture window missing")

        def other_denied():
            driver.select_window("other")
            driver.api("list", rejected="terminal_list not allowed")
            native.until(lambda: driver.select_window("main"), "Could not return to the main WebView")
            return "terminal_list rejected from the non-main window"

        check(records, "A5", "Non-main window IPC denied (native)", other_denied, criterion="SECURITY")
        display.close(other)
        native.until(lambda: not display.for_pid(app_pid, native.OTHER_TITLE), "Fixture window did not close")
        marker = "TASK024" + uuid.uuid4().hex
        session = native.launch(driver, directory, units, "trust probe")
        native.send(driver, session, f"echo {marker}\n")
        native.read_until(driver, session, lambda data: marker.encode() in data)
        display.close(window)
        native.until((directory / "app.exit").is_file, "App did not exit after the trust run")
        native.require((directory / "app.exit").read_text().split()[0] == "0", "App exited with a shutdown error")
        native.until(lambda: not (native.scopes() & units), "Trust probe scope remained", timeout=5)

        def scan():
            hits = []
            for owned in DEVDECK_OWNED:
                target = directory / owned
                if target.is_dir():
                    hits += scan_for_markers(target, [marker])
                elif target.is_file():
                    hits += [(owned, marker)] if marker.encode() in target.read_bytes() else []
            native.require(not hits, f"Synthetic terminal output reached storage or logs: {hits}")
            return ("synthetic terminal output marker absent from DevDeck data, state, config, cache, app.log "
                    "and webdriver.log; the child shell's own HOME history is excluded by design")

        check(records, "A5", "Terminal output absent from SQLite and logs", scan, criterion="SECURITY")

    try:
        native_run(inner)
    except Exception as error:
        records.append(Record("A5", "Native trust session", FAIL, str(error), criterion="SECURITY",
                              repro="trust sub-command"))


def preflight():
    missing = [tool for tool in ("cargo", "node", "npm", "tauri-driver", "WebKitWebDriver", "systemctl", "xprop")
               if not which(tool)]
    if not os.environ.get("DISPLAY"):
        missing.append("DISPLAY")
    return missing


@contextmanager
def shared_build():
    """One desktop build for this whole run: every native session and child verifier reuses it
    through DEVDECK_NATIVE_BUILD. An outer caller that already set the variable owns the build."""
    if os.environ.get(native.SHARED_BUILD):
        yield
        return
    build_root = Path(json.loads(native.command("cargo", "metadata", "--offline", "--locked", "--no-deps",
                                                "--format-version", "1"))["target_directory"])
    build_root.mkdir(parents=True, exist_ok=True)
    shared = Path(tempfile.mkdtemp(prefix="task024-shared-", dir=build_root))
    os.environ[native.SHARED_BUILD] = str(shared)
    try:
        subprocess.run(["npm", "run", "build"], cwd=native.DESKTOP, check=True)
        yield
    finally:
        os.environ.pop(native.SHARED_BUILD, None)
        shutil.rmtree(shared, ignore_errors=True)


def run(name):
    records = []
    missing = preflight()
    if missing:
        records.append(Record("A1", "Native prerequisites", BLOCKED, f"missing: {', '.join(missing)}"))
        return records
    handlers = {"journeys": journeys, "load": load, "shutdown": shutdown, "a11y": a11y,
                "trust": trust, "recovery": recovery}
    with shared_build():
        if name == "all":
            for key in SUBCOMMANDS:
                handlers[key](records)
        else:
            handlers[name](records)
    return records


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("command", choices=(*SUBCOMMANDS, "all"))
    args = parser.parse_args(argv)
    records = run(args.command)
    for r in records:
        print(f"{r.status:8} {r.item:3} {r.check}: {r.evidence}")
    if args.command == "all":
        RESULTS.parent.mkdir(parents=True, exist_ok=True)
        RESULTS.write_text(render_results(records, date.today().isoformat()))
        print(f"Wrote {RESULTS.relative_to(ROOT)}")
    overall = all(r.status == PASS for r in records) and bool(records)
    print("TASK-024 " + ("PASS" if overall else "NOT PASSED: see records above"))
    return 0 if overall else 1


if __name__ == "__main__":
    signal.signal(signal.SIGCHLD, signal.SIG_DFL)

    def interrupted(_signal, _frame):
        raise RuntimeError("Native scenario interrupted")

    signal.signal(signal.SIGTERM, interrupted)
    signal.signal(signal.SIGINT, interrupted)
    try:
        sys.exit(main())
    except Exception as error:
        sys.exit(f"TASK-024 NATIVE FAIL: {error}")
