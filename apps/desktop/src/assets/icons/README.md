# DevDeck UI icons

A collection of 24 original, hand-authored outline SVGs for the terminal design system. No third-party icon artwork is used.

## Files and naming

Icons live in `icons/`. Use kebab-case names: `<category>-<concept>.svg`. General-purpose icons use the standalone names `inbox.svg` and `settings.svg`. Role icons use the `role-` prefix. The preview is self-contained and can be opened offline.

| Category | File | Meaning |
| --- | --- | --- |
| Status | `status-done.svg` | Done |
| Status | `status-working.svg` | Working |
| Status | `status-waiting.svg` | Waiting |
| Status | `status-failed.svg` | Failed |
| Status | `status-sleeping.svg` | Sleeping |
| Roles | `role-lead.svg` | Lead |
| Roles | `role-coder.svg` | Coder |
| Roles | `role-reviewer.svg` | Reviewer |
| Roles | `role-watchdog.svg` | Watchdog |
| Music | `music-play.svg` | Play |
| Music | `music-pause.svg` | Pause |
| Music | `music-next.svg` | Next |
| Music | `music-previous.svg` | Previous |
| Music | `music-note.svg` | Music note |
| Machine | `machine-cpu.svg` | CPU |
| Machine | `machine-ram.svg` | RAM |
| Machine | `machine-disk.svg` | Disk |
| Machine | `machine-temperature.svg` | Temperature |
| Machine | `machine-battery.svg` | Battery |
| Git | `git-branch.svg` | Branch |
| Git | `git-commit.svg` | Commit |
| Git | `git-diff.svg` | Diff |
| Other | `inbox.svg` | Inbox / decisions |
| Other | `settings.svg` | Settings |

## Drawing contract

- `width="24" height="24" viewBox="0 0 24 24"`.
- `fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"` on the root. Stroke scales naturally with the icon dimensions.
- Approximately two units of clear space around the artwork, rounded joins and caps, economical geometric paths. No embedded styles, gradients, text, scripts, logos, or raster images.
- The neutral icon colors are `#C4D4D5` on dark `#101B20`, and `#304047` on light `#F1F5F5`. The brand accent is `#14B8A6`.
- Use existing semantic design tokens for status: done `#22C55E`, working `#3B82F6`, waiting `#F59E0B`, failed `#EF4444`, sleeping `#9CA3AF`. Do not hardcode these in components.
- Exact status swatches are included on both backgrounds. Some raw status colors have insufficient contrast on light surfaces: use the design system's contrast-qualified status foreground tokens or appropriate badge surfaces for production. Never rely on color alone to convey status; add a visible label or an accessible name.

## React / TypeScript

Import SVGs as components with an SVG-to-React build integration (for example, `vite-plugin-svgr` in a Vite project). It is optional and is not bundled in this archive. Add the plugin to the project's existing configuration; do not replace other plugins.

```ts
// vite.config.ts (excerpt)
import svgr from 'vite-plugin-svgr';
// Add svgr() to the existing plugins array.
```

```ts
// vite-env.d.ts
/// <reference types="vite-plugin-svgr/client" />
```

```tsx
import DoneIcon from './icons/status-done.svg?react';
import InboxIcon from './icons/inbox.svg?react';

export function TaskDone() {
  return (
    <span className="task-done">
      <DoneIcon width={16} height={16} aria-hidden="true" focusable="false" />
      Done
    </span>
  );
}

export function DecisionsButton() {
  return (
    <button type="button" aria-label="Open pending decisions">
      <InboxIcon width={24} height={24} aria-hidden="true" focusable="false" />
    </button>
  );
}
```

```css
/* Reference the existing semantic design tokens in your app. */
.task-done { color: var(--status-done-fg); }
```

The SVG's `currentColor` inherits the parent's CSS `color`, so no SVG editing is required. For a standalone meaningful icon, provide an accessible name (for example `role="img" aria-label="Done"`). For decorative icons, use `aria-hidden="true"`. An SVG used via an external `<img>` does not inherit the host element's `color`; prefer component imports for theme-aware rendering. Use existing size tokens or utilities for production dimensions; the numeric dimensions above demonstrate the intended sizes only.

## Preview

Open `preview.html` in a browser. It embeds the exact drawing geometry from all 24 source files and shows 16, 24 and 32 pixel samples on both themes, including fixed status colors and an accent example. No connection or build step is required.
