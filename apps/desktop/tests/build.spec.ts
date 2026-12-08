import { expect, test } from '@playwright/test';
import { build } from 'vite';
import { decodeTerminalFrame } from '../src/terminal-api';

test('terminal frame decoder accepts the wire layout and rejects malformed frames', () => {
  const frame = new Uint8Array(12);
  new DataView(frame.buffer).setBigUint64(0, 0x0012030405060708n, true);
  frame[8] = 1;
  frame.set([0, 255, 195], 9);
  expect(decodeTerminalFrame(frame.buffer)).toEqual({
    offset: Number(0x0012030405060708n), finished: true, bytes: new Uint8Array([0, 255, 195]),
  });
  expect(() => decodeTerminalFrame(new ArrayBuffer(8))).toThrow(/invalid output frame/);
  const invalidFlag = new Uint8Array(9);
  invalidFlag[8] = 2;
  expect(() => decodeTerminalFrame(invalidFlag.buffer)).toThrow(/invalid output frame/);
});

test('the production entry point loads the DevDeck layout stylesheet', async () => {
  const result = await build({
    configLoader: 'runner',
    build: { write: false },
  });
  const assets = (Array.isArray(result) ? result : [result])
    .flatMap(bundle => 'output' in bundle ? bundle.output : [])
    .filter(file => file.type === 'asset');
  const html = String(assets.find(file => file.fileName === 'index.html')?.source ?? '');
  const stylesheetLinks = html.match(/<link\b[^>]*\brel="stylesheet"[^>]*>/g) ?? [];
  const linkedStyles = assets.filter(file => file.fileName.endsWith('.css') &&
    stylesheetLinks.some(link => link.includes(`href="/${file.fileName}"`)));

  expect(html, 'Vite should emit the desktop entry point').not.toBe('');
  expect(linkedStyles, 'the entry point should load a generated stylesheet').not.toHaveLength(0);
  expect(linkedStyles.map(file => String(file.source)).join('\n'),
    'xterm fit needs a sized terminal container').toMatch(/\.terminal-screen\s*\{\s*(?:[^}]*;\s*)?height\s*:\s*clamp\(/);
});
