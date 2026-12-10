import { FitAddon } from '@xterm/addon-fit';
import { SearchAddon } from '@xterm/addon-search';
import { Terminal } from '@xterm/xterm';
import '@xterm/xterm/css/xterm.css';
import { ClipboardPaste, Copy, Eraser, Search } from 'lucide-react';
import { useEffect, useId, useRef, useState } from 'react';
import { errorMessage, finished, terminalApi, type Session } from './terminal-api';

const acceptsInput = (state: Session['state']) => state === 'running' || state === 'starting';

const INPUT_CHUNK_SIZE = 8192;
const READ_RETRY_DELAY_MS = 1000;
// Bounds the reads that search makes over the engine's retained output.
const MAX_RETAINED_READS = 64;
// Debounces the retained-output check and lets a newer keystroke supersede it.
const RETAINED_DEBOUNCE_MS = 250;
const inputQueues = new Map<string, Promise<void>>();

function stripAnsi(text: string) {
  return text.replace(/\x1b\[[0-?]*[ -\/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[@-Z\\-_]/g, '');
}

export function TerminalView({ session, onError, focusOtherPane }: {
  session: Session;
  onError: (error: string) => void;
  focusOtherPane?: () => void;
}) {
  const hintId = useId();
  const searchButton = useRef<HTMLButtonElement>(null);
  const host = useRef<HTMLDivElement>(null);
  const terminal = useRef<Terminal | null>(null);
  const search = useRef<SearchAddon | null>(null);
  // The engine queues input from Starting on (its command channel exists before the process
  // spawns), and the CLI may prompt before the next list poll reports Running (BL-097).
  const live = useRef(acceptsInput(session.state));
  const sessionFinished = useRef(finished(session.state));
  const onErrorRef = useRef(onError);
  onErrorRef.current = onError;
  const focusOtherPaneRef = useRef(focusOtherPane);
  focusOtherPaneRef.current = focusOtherPane;
  const sendInput = useRef<(bytes: Uint8Array) => void>(() => {});
  const pasteClipboard = useRef<() => void>(() => {});
  const fitTerminal = useRef<() => void>(() => {});
  const [searching, setSearching] = useState(false);
  const [query, setQuery] = useState('');
  const [found, setFound] = useState(true);
  const [retained, setRetained] = useState(false);
  const [checking, setChecking] = useState(false);
  const findRequest = useRef(0);

  useEffect(() => {
    live.current = acceptsInput(session.state);
    sessionFinished.current = finished(session.state);
    if (terminal.current) terminal.current.options.disableStdin = !live.current;
    fitTerminal.current();
  }, [session.state]);

  useEffect(() => {
    if (!host.current) return;
    const fit = new FitAddon();
    const find = new SearchAddon();
    const motion = matchMedia('(prefers-reduced-motion: reduce)');
    const term = new Terminal({
      allowProposedApi: true,
      scrollback: 4000,
      fontFamily: '"Cascadia Mono", "DejaVu Sans Mono", monospace',
      fontSize: 14,
      lineHeight: 1.2,
      cursorBlink: !motion.matches,
      disableStdin: !live.current,
      theme: { background: '#0e131b', foreground: '#d5e0ef', cursor: '#76e3ba', selectionBackground: '#374d5e' },
    });
    term.loadAddon(fit);
    term.loadAddon(find);
    term.open(host.current);
    term.textarea?.setAttribute('aria-label', 'Terminal input');
    term.textarea?.setAttribute('aria-describedby', hintId);
    const updateMotion = () => { term.options.cursorBlink = !motion.matches; };
    motion.addEventListener('change', updateMotion);
    terminal.current = term;
    search.current = find;

    const element = host.current;
    let disposed = false;
    let retryTimer: ReturnType<typeof setTimeout> | undefined;
    let cancelRetry: (() => void) | undefined;
    let resizeQueue = Promise.resolve();
    let lastSize = '';
    const write = (data: string | Uint8Array) => new Promise<void>(resolve => term.write(data, resolve));
    sendInput.current = bytes => {
      if (disposed || !live.current || !bytes.length) return;
      const id = session.id;
      // An accepted write outlives its view, including all bracketed paste frames.
      // Reopening this session queues new input behind the accepted write.
      const pending: Promise<void> = (inputQueues.get(id) ?? Promise.resolve()).then(async () => {
        for (let index = 0; index < bytes.length; index += INPUT_CHUNK_SIZE) {
          await terminalApi.input(id, bytes.subarray(index, index + INPUT_CHUNK_SIZE));
        }
      }).catch(error => {
        onErrorRef.current(`Terminal input interrupted: ${errorMessage(error)}`);
      }).finally(() => {
        if (inputQueues.get(id) === pending) inputQueues.delete(id);
      });
      inputQueues.set(id, pending);
    };
    const encode = new TextEncoder();
    term.onData(data => sendInput.current(encode.encode(data)));
    term.onBinary(data => {
      sendInput.current(Uint8Array.from(data, char => char.charCodeAt(0)));
    });
    pasteClipboard.current = () => {
      if (!live.current) return;
      if (!navigator.clipboard) {
        onErrorRef.current('Use the system paste shortcut to paste into the terminal.');
        return;
      }
      // xterm handles bracketed paste and sends the result through onData.
      void navigator.clipboard.readText().then(text => {
        if (disposed || !live.current) {
          onErrorRef.current('Paste interrupted before any input was sent.');
          return;
        }
        term.paste(text);
      }).catch(error => onErrorRef.current(errorMessage(error)));
    };
    term.attachCustomKeyEventHandler(event => {
      if (event.key === 'F6' && !event.altKey && event.ctrlKey && !event.metaKey) {
        const moveFocus = event.shiftKey ? focusOtherPaneRef.current : () => searchButton.current?.focus();
        if (moveFocus && event.type === 'keydown') {
          event.preventDefault();
          moveFocus();
        }
        if (moveFocus) return false;
      }
      if (event.type !== 'keydown' || !event.ctrlKey || !event.shiftKey || !navigator.clipboard) return true;
      if (event.code === 'KeyC' && term.hasSelection()) {
        event.preventDefault();
        void navigator.clipboard.writeText(term.getSelection())
          .catch(error => { if (!disposed) onErrorRef.current(errorMessage(error)); });
        return false;
      }
      if (event.code === 'KeyV' && live.current) {
        event.preventDefault();
        pasteClipboard.current();
        return false;
      }
      return true;
    });
    const resize = () => {
      if (disposed || !element.clientWidth || !element.clientHeight) return;
      const proposed = fit.proposeDimensions();
      if (!proposed || !(proposed.cols >= 1 && proposed.rows >= 1)) return;
      const cols = Math.min(1000, proposed.cols);
      const rows = Math.min(1000, proposed.rows);
      if (cols !== term.cols || rows !== term.rows) term.resize(cols, rows);
      const dimensions = `${cols}x${rows}`;
      if (live.current && dimensions !== lastSize) {
        lastSize = dimensions;
        resizeQueue = resizeQueue.then(() => {
          if (disposed || !live.current) return;
          return terminalApi.resize(session.id, cols, rows);
        }).catch(error => {
          if (lastSize === dimensions) lastSize = '';
          if (!disposed && live.current) onErrorRef.current(errorMessage(error));
        });
      }
    };
    fitTerminal.current = resize;
    const observer = new ResizeObserver(resize);
    observer.observe(element);
    resize();

    void (async () => {
      let offset = 0;
      let errored = false;
      while (!disposed) {
        try {
          const chunk = await terminalApi.read(session.id, offset);
          if (disposed) return;
          errored = false;
          if (chunk.offset > offset) await write('\r\n[Earlier output is no longer available]\r\n');
          if (disposed) return;
          if (chunk.bytes.length) await write(chunk.bytes);
          offset = chunk.offset + chunk.bytes.length;
          if (chunk.finished) return;
        } catch (error) {
          if (disposed) return;
          if (!errored) {
            errored = true;
            onErrorRef.current(errorMessage(error));
          }
          if (sessionFinished.current) return;
          await new Promise<void>(resolve => {
            cancelRetry = resolve;
            retryTimer = setTimeout(() => {
              retryTimer = undefined;
              cancelRetry = undefined;
              resolve();
            }, READ_RETRY_DELAY_MS);
          });
        }
      }
    })();
    return () => {
      disposed = true;
      findRequest.current++;
      if (retryTimer !== undefined) {
        clearTimeout(retryTimer);
        retryTimer = undefined;
      }
      cancelRetry?.();
      terminal.current = null;
      search.current = null;
      fitTerminal.current = () => {};
      sendInput.current = () => {};
      pasteClipboard.current = () => {};
      observer.disconnect();
      motion.removeEventListener('change', updateMotion);
      term.dispose();
    };
  }, [hintId, session.id]);

  // xterm keeps only its scrollback. The engine retains more output, so a miss
  // there is checked against the retained bytes before reporting no match.
  async function retainedContains(value: string, request: number) {
    const decoder = new TextDecoder();
    let text = '';
    let offset = 0;
    for (let reads = 0; reads < MAX_RETAINED_READS; reads++) {
      if (request !== findRequest.current) return false;
      const chunk = await terminalApi.read(session.id, offset);
      if (request !== findRequest.current) return false;
      text += decoder.decode(chunk.bytes, { stream: true });
      offset = chunk.offset + chunk.bytes.length;
      if (chunk.finished || !chunk.bytes.length) break;
    }
    return stripAnsi(text).toLowerCase().includes(stripAnsi(value).toLowerCase());
  }

  async function find(value: string, previous = false) {
    setQuery(value);
    const request = ++findRequest.current;
    setRetained(false);
    if (!value) {
      search.current?.clearDecorations();
      setFound(true);
      setChecking(false);
      return;
    }
    const inScrollback = (previous ? search.current?.findPrevious(value) : search.current?.findNext(value)) ?? false;
    setFound(inScrollback);
    if (inScrollback) {
      setChecking(false);
      return;
    }
    setChecking(true);
    await new Promise<void>(resolve => setTimeout(resolve, RETAINED_DEBOUNCE_MS));
    if (request !== findRequest.current) return;
    try {
      const inRetained = await retainedContains(value, request);
      if (request === findRequest.current) setRetained(inRetained);
    } catch (error) {
      if (request === findRequest.current) onErrorRef.current(errorMessage(error));
    } finally {
      if (request === findRequest.current) setChecking(false);
    }
  }

  return <>
    <div className="terminal-tools">
      <span className="terminal-path" title={session.launch.cwd}>{session.launch.cwd}</span>
      <button ref={searchButton} className="icon-button" aria-label="Search terminal output" aria-pressed={searching}
        onClick={() => { setSearching(!searching); if (searching) find(''); }}><Search size={16} /></button>
      <button className="icon-button" aria-label="Copy terminal selection" onClick={() => {
        const selection = terminal.current?.getSelection();
        if (selection) {
          if (!navigator.clipboard) onError('Use the system copy shortcut to copy your selection.');
          else void navigator.clipboard.writeText(selection).catch(error => onError(errorMessage(error)));
        }
      }}><Copy size={16} /></button>
      <button className="icon-button" aria-label="Paste into terminal" disabled={!acceptsInput(session.state)}
        onClick={() => pasteClipboard.current()}><ClipboardPaste size={16} /></button>
      <button className="icon-button" aria-label="Clear terminal display" onClick={() => terminal.current?.clear()}><Eraser size={16} /></button>
    </div>
    {searching && <form className="terminal-search" onSubmit={event => { event.preventDefault(); find(query); }}>
      <input autoFocus aria-label="Find in terminal" placeholder="Find in terminal" value={query} onChange={event => find(event.target.value)} />
      <button type="button" disabled={!query} onClick={() => find(query, true)}>Previous match</button>
      <button type="submit" disabled={!query}>Next match</button>
      <span role="status">{found ? '' : checking ? 'Searching…' : retained ? 'Match is outside the scrollback' : 'No match'}</span>
    </form>}
    <p className="terminal-hint muted" id={hintId}>Press Ctrl+F6 to focus the toolbar.{focusOtherPane &&
      ' Press Ctrl+Shift+F6 to focus the other pane.'}</p>
    <div className="terminal-screen"><div className="terminal-grid" ref={host} /></div>
  </>;
}
