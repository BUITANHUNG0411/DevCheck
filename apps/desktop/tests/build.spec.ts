import { expect, test } from '@playwright/test';
import { build } from 'vite';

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
