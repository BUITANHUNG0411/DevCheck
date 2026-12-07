import { FitAddon } from '@xterm/addon-fit';
import { SearchAddon } from '@xterm/addon-search';
import { Terminal } from '@xterm/xterm';
import '@xterm/xterm/css/xterm.css';
import { Copy, Eraser, Search } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { errorMessage, terminalApi, type Session } from './terminal-api';

export function TerminalView({ session, onError }: { session: Session; onError: (error: string) => void }) {
  const searchButton = useRef<HTMLButtonElement>(null);
  const host = useRef<HTMLDivElement>(null);
  const terminal = useRef<Terminal | null>(null);
  const search = useRef<SearchAddon | null>(null);
  const live = useRef(session.state === 'running');
  const sendInput = useRef<(bytes: Uint8Array) => void>(() => {});
  const fitTerminal = useRef<() => void>(() => {});
  const [searching, setSearching] = useState(false);
  const [query, setQuery] = useState('');
  const [found, setFound] = useState(true);

  useEffect(() => {
    live.current = session.state === 'running';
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
    term.textarea?.setAttribute('aria-describedby', 'terminal-keyboard-hint');
    const updateMotion = () => { term.options.cursorBlink = !motion.matches; };
    motion.addEventListener('change', updateMotion);
    terminal.current = term;
    search.current = find;

    const element = host.current;
    let disposed = false;
    let attached = false;
    let inputQueue = Promise.resolve();
    let lastSize = '';
    const write = (data: string | Uint8Array) => new Promise<void>(resolve => term.write(data, resolve));
    sendInput.current = bytes => {
      if (!live.current) return;
      inputQueue = inputQueue.then(async () => {
        for (let index = 0; !disposed && index < bytes.length; index += 8192) {
          await terminalApi.input(session.id, bytes.subarray(index, index + 8192));
        }
      }).catch(error => { if (!disposed && live.current) onError(errorMessage(error)); });
    };
    const encode = new TextEncoder();
    term.onData(data => { if (attached) sendInput.current(encode.encode(data)); });
    term.onBinary(data => {
      if (attached) sendInput.current(Uint8Array.from(data, char => char.charCodeAt(0)));
    });
    term.attachCustomKeyEventHandler(event => {
      if (event.key === 'F6' && !event.altKey && event.ctrlKey && !event.metaKey && !event.shiftKey) {
        if (event.type === 'keydown') {
          event.preventDefault();
          searchButton.current?.focus();
        }
        return false;
      }
      if (event.type !== 'keydown' || !event.ctrlKey || !event.shiftKey || !navigator.clipboard) return true;
      if (event.code === 'KeyC') {
        void navigator.clipboard.writeText(term.getSelection()).catch(error => onError(errorMessage(error)));
        return false;
      }
      if (event.code === 'KeyV' && live.current) {
        void navigator.clipboard.readText().then(text => { if (!disposed) term.paste(text); })
          .catch(error => onError(errorMessage(error)));
        return false;
      }
      return true;
    });
    const resize = () => {
      if (disposed || !element.clientWidth || !element.clientHeight) return;
      fit.fit();
      const dimensions = `${term.cols}x${term.rows}`;
      if (live.current && dimensions !== lastSize) {
        lastSize = dimensions;
        void terminalApi.resize(session.id, term.cols, term.rows).catch(error => {
          lastSize = '';
          if (!disposed && live.current) onError(errorMessage(error));
        });
      }
    };
    fitTerminal.current = resize;
    const observer = new ResizeObserver(resize);
    observer.observe(element);
    resize();

    void (async () => {
      let offset = 0;
      while (!disposed) {
        const chunk = await terminalApi.read(session.id, offset);
        if (disposed) return;
        if (chunk.offset > offset) await write('\r\n[Earlier output is no longer available]\r\n');
        if (disposed) return;
        if (chunk.bytes.length) await write(chunk.bytes);
        offset = chunk.offset + chunk.bytes.length;
        if (chunk.finished) return;
        attached = true;
      }
    })().catch(error => { if (!disposed) onError(errorMessage(error)); });
    return () => {
      disposed = true;
      terminal.current = null;
      search.current = null;
      fitTerminal.current = () => {};
      observer.disconnect();
      motion.removeEventListener('change', updateMotion);
      term.dispose();
    };
  }, [session.id, onError]);

  function find(value: string) {
    setQuery(value);
    if (!value) {
      search.current?.clearDecorations();
      setFound(true);
    } else {
      setFound(search.current?.findNext(value) ?? false);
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
      <button className="icon-button" aria-label="Clear terminal display" onClick={() => terminal.current?.clear()}><Eraser size={16} /></button>
    </div>
    {searching && <form className="terminal-search" onSubmit={event => { event.preventDefault(); find(query); }}>
      <input autoFocus aria-label="Find in terminal" placeholder="Find in terminal" value={query} onChange={event => find(event.target.value)} />
      <button type="submit" disabled={!query}>Next match</button>
      <span role="status">{found ? '' : 'No match'}</span>
    </form>}
    <p className="terminal-hint muted" id="terminal-keyboard-hint">Press Ctrl+F6 to move focus from terminal input to the toolbar.</p>
    <div className="terminal-screen" ref={host} />
  </>;
}
