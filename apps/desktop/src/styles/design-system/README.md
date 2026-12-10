# DevDeck / terminal design tokens

Dark-first design system for a compact desktop agent workspace. The approved mascot palette is preserved verbatim in `--palette-*`; semantic UI colors may differ by theme to meet contrast requirements. No additional palette is included.

## Files

- `tokens.css`: canonical runtime variables, aliases, theme selectors and reduced-motion behavior.
- `tokens.json`: same resolved values per theme, shared tokens, alias map, reduced-motion values and terminal objects for tooling.
- `tailwind.preset.ts`: Tailwind 3 TypeScript preset, including shadcn/ui semantic colors, spacing, typography and layout.
- `tailwind.theme.css`: Tailwind 4 CSS-first bridge (recommended for a new integration).
- `xterm-theme.ts`: xterm.js `ITheme` objects, plus recommended contrast option.
- `preview.html`: offline comparison and component specimens; keep it beside `tokens.css`.

## Theme selection

Import `tokens.css` once at the app root. Default is dark. Set the root attribute to `data-theme="dark"`, `data-theme="light"`, or `data-theme="system"`. System follows `prefers-color-scheme`, including changes while the app is open. Do not add independent `.dark` color overrides; semantic tokens work without `dark:` variants. For portals, mount within the themed root or synchronize the root attribute. The `color-scheme` property also keeps native controls aligned. Reduced motion zeroes the three duration tokens; components must use them and avoid independent looping animations.

## Tailwind + shadcn/ui

**Tailwind 4 (recommended)**: copy all token files into the design-system folder. In the app's main CSS, import:

```css
@import "tailwindcss";
@import "./tokens.css";
@import "./tailwind.theme.css";
```

Keep any project-specific animation imports needed by installed components. Replace generated shadcn theme color/radius declarations with this system, and keep `tailwind.cssVariables: true` in `components.json` (v4 `tailwind.config` is empty). The bridge uses `@theme inline`; do not also apply the legacy preset. Tokens such as `bg-background text-foreground`, `bg-card`, `bg-primary text-primary-foreground`, `bg-accent text-accent-foreground`, `text-muted-foreground`, `border-input`, `ring-ring`, `w-sidebar`, `h-header`, `h-statusbar`, `text-2xs`, `font-mono`, `rounded-md`, `z-modal`, and `duration-fast` are available. For widths not directly mapped, use `var(--...)` rather than inventing a literal. The `dd-*` bridge-only variables prevent namespace self-reference; do not consume them in app components.

**Tailwind 3:** import the preset in your app's configuration:

```ts
import type { Config } from "tailwindcss";
import preset from "./tailwind.preset";

export default {
  content: ["./index.html", "./src/**/*.{ts,tsx}"],
  presets: [preset],
} satisfies Config;
```

Import `tokens.css` in the global stylesheet. Colors are complete CSS color values, not HSL channels; do not wrap `var(--primary)` with `hsl()`. In v3, slash opacity modifiers on these hex-backed variables are not guaranteed to work; use the explicit semantic states instead. In both versions audit generated component recipes: replace `hover:bg-primary/90` with `hover:bg-primary-hover`, `active:bg-primary-active`, use `border-input` for meaningful control boundaries, `ring-ring` with an offset on the surrounding surface, and `bg-destructive text-destructive-foreground` for a destructive button. Use `hover:bg-destructive-hover` and `active:bg-destructive-active`. The token system does not by itself certify all upstream component recipes, opacity modifiers, disabled states or third-party content. Use a visible text label or icon alongside color for every status. The subtle border token is only for decorative separators; the strong input border is for controls. Never rely on a change in surface color alone to convey state.

## xterm.js

```ts
import { Terminal } from "@xterm/xterm";
import { terminalThemes, terminalAccessibilityOptions } from "./xterm-theme";

const terminal = new Terminal({
  ...terminalAccessibilityOptions,
  theme: terminalThemes.dark,
});
// When effective theme changes (including system preference):
terminal.options.theme = terminalThemes.light;
```

Set the initial theme to the effective app theme; subscribe to `matchMedia('(prefers-color-scheme: light)')` for system mode and update `terminal.options.theme` whenever effective theme changes. Apply the font and font size from CSS tokens using `getComputedStyle` as needed. The dark ANSI black (`#304047`) and brightBlack (`#5B6F76`) are intentionally dark so TUI background cells, status bars and selections retain their intended appearance. The light palette is unchanged. Fourteen of sixteen dark ANSI foregrounds and all sixteen light ANSI foregrounds meet 4.5:1 without correction. The two dark neutral slots are intentional exceptions when used as raw foregrounds on the default terminal background. The required `minimumContrastRatio: 4.5` terminal option dynamically adjusts rendered foregrounds where supported, without lightening ANSI background cells. It must be passed to each Terminal instance, not placed inside ITheme. Magenta remains available as an ANSI slot, not a mascot or UI palette accent. Applications can emit arbitrary foreground/background combinations, truecolor, reverse video or dim text; these cannot all be certified by a fixed palette. Keep the supplied minimum contrast option enabled and verify real TUI flows, including selection, inverse video, and alternate screen. No claim is made that every possible escape sequence yields AA.

## Rules for AI coders

1. Use semantic tokens or their mapped utilities only. Never hardcode colors or pixel dimensions in components (including arbitrary utilities with literal values). Zero, percentages and intrinsic/flexible sizing are allowed when not replacing a design token. Use explicit layout tokens for sidebar, header and status bar.
2. Use status colors exclusively for their matching state. Raw `--status-*` colors and `--palette-*` are identity references, not general text/interactive colors. Use `--status-*-fg` with `--status-*-bg` for readable status labels, borders and icons; raw status swatches must be decorative or paired with an accessible outline/label. Do not use raw green or gray as text on arbitrary surfaces. Danger actions use the destructive semantic pair, not a status badge color.
3. Do not invent new tokens, hardcode a new palette, or modify existing values without approval. Update CSS, JSON, mappings, preview and contrast checks together when approved changes are made.
4. Keep text at 11–20px using the typography scale; use 4px spacing steps, 4/6/8px radii, minimal shadows and motion tokens. Use `--font-ui` and `--font-mono`. Treat the 11px size as dense metadata, not primary body text.
5. Use `--text-primary`, `--text-secondary`, and `--text-muted` on the four neutral surfaces. Inverse text is only for an explicitly tested solid action fill; do not place it on arbitrary backgrounds. Use component foreground/background pairs exactly, including selection. Never reduce foreground opacity to simulate muted text. Ensure keyboard focus remains visible, and reserve adequate focus offset.
6. Use consistent status labels: done, working, waiting, failed, sleeping. Use a label or distinct icon, never color alone. Respect reduced motion and use semantic roles and keyboard navigation. Verify components at both themes and compact sizes before merging.

## Accessibility verification

Ratios below are computed from literal sRGB values using the WCAG relative-luminance formula `(Llighter + 0.05) / (Ldarker + 0.05)`. Normal text is checked at **4.5:1**; meaningful UI boundaries, status icons and focus indicators at **3:1**. Ratios are displayed rounded to two decimals; pass/fail uses unrounded values. The table covers the supported text/background combinations, all action states, status labels and boundaries, focus and terminal foregrounds. Decorative borders, scrim, shadows and raw palette swatches are not text surfaces or required UI boundaries. Raw status colors are fixed by contract and may fail if used as plain text or unoutlined icons on some surfaces; accessible semantic foregrounds are provided instead. No arbitrary token combinations are sanctioned. These are color-contrast checks, not a complete accessibility conformance audit.

| Pair | Dark | Light | Minimum |
|---|---:|---:|---:|
| text-primary on bg-app | 16.10:1 | 14.04:1 | 4.5:1 |
| text-primary on bg-panel | 14.31:1 | 15.42:1 | 4.5:1 |
| text-primary on bg-raised | 12.40:1 | 13.09:1 | 4.5:1 |
| text-primary on bg-overlay | 11.04:1 | 14.72:1 | 4.5:1 |
| text-secondary on bg-app | 11.44:1 | 8.40:1 | 4.5:1 |
| text-secondary on bg-panel | 10.17:1 | 9.22:1 | 4.5:1 |
| text-secondary on bg-raised | 8.81:1 | 7.83:1 | 4.5:1 |
| text-secondary on bg-overlay | 7.85:1 | 8.80:1 | 4.5:1 |
| text-muted on bg-app | 8.57:1 | 5.77:1 | 4.5:1 |
| text-muted on bg-panel | 7.61:1 | 6.34:1 | 4.5:1 |
| text-muted on bg-raised | 6.60:1 | 5.38:1 | 4.5:1 |
| text-muted on bg-overlay | 5.88:1 | 6.05:1 | 4.5:1 |
| Primary | 7.03:1 | 5.50:1 | 4.5:1 |
| Danger | 4.65:1 | 6.52:1 | 4.5:1 |
| Primary boundary on bg-app | 7.03:1 | 5.01:1 | 3:1 |
| Danger boundary on bg-app | 4.65:1 | 5.94:1 | 3:1 |
| Primary boundary on bg-panel | 6.25:1 | 5.50:1 | 3:1 |
| Danger boundary on bg-panel | 4.13:1 | 6.52:1 | 3:1 |
| Primary boundary on bg-raised | 5.42:1 | 4.67:1 | 3:1 |
| Danger boundary on bg-raised | 3.58:1 | 5.54:1 | 3:1 |
| Primary boundary on bg-overlay | 4.82:1 | 5.25:1 | 3:1 |
| Danger boundary on bg-overlay | 3.19:1 | 6.23:1 | 3:1 |
| Primary-hover | 8.84:1 | 6.65:1 | 4.5:1 |
| Danger-hover | 6.33:1 | 7.74:1 | 4.5:1 |
| Primary boundary-hover on bg-app | 8.84:1 | 6.06:1 | 3:1 |
| Danger boundary-hover on bg-app | 6.33:1 | 7.04:1 | 3:1 |
| Primary boundary-hover on bg-panel | 7.85:1 | 6.65:1 | 3:1 |
| Danger boundary-hover on bg-panel | 5.62:1 | 7.74:1 | 3:1 |
| Primary boundary-hover on bg-raised | 6.81:1 | 5.65:1 | 3:1 |
| Danger boundary-hover on bg-raised | 4.87:1 | 6.57:1 | 3:1 |
| Primary boundary-hover on bg-overlay | 6.06:1 | 6.35:1 | 3:1 |
| Danger boundary-hover on bg-overlay | 4.34:1 | 7.39:1 | 3:1 |
| Primary-active | 6.13:1 | 8.22:1 | 4.5:1 |
| Danger-active | 5.45:1 | 9.60:1 | 4.5:1 |
| Primary boundary-active on bg-app | 6.13:1 | 7.49:1 | 3:1 |
| Danger boundary-active on bg-app | 5.45:1 | 8.74:1 | 3:1 |
| Primary boundary-active on bg-panel | 5.45:1 | 8.22:1 | 3:1 |
| Danger boundary-active on bg-panel | 4.84:1 | 9.60:1 | 3:1 |
| Primary boundary-active on bg-raised | 4.72:1 | 6.98:1 | 3:1 |
| Danger boundary-active on bg-raised | 4.19:1 | 8.15:1 | 3:1 |
| Primary boundary-active on bg-overlay | 4.20:1 | 7.85:1 | 3:1 |
| Danger boundary-active on bg-overlay | 3.74:1 | 9.16:1 | 3:1 |
| Accent surface / active tab | 8.22:1 | 6.77:1 | 4.5:1 |
| Selected text | 7.52:1 | 10.27:1 | 4.5:1 |
| Secondary button | 12.40:1 | 13.09:1 | 4.5:1 |
| done badge label | 8.75:1 | 6.23:1 | 4.5:1 |
| done badge border | 8.75:1 | 6.23:1 | 3:1 |
| done status icon on bg-app | 12.07:1 | 6.47:1 | 3:1 |
| done status icon on bg-panel | 10.72:1 | 7.11:1 | 3:1 |
| done status icon on bg-raised | 9.29:1 | 6.04:1 | 3:1 |
| done status icon on bg-overlay | 8.28:1 | 6.79:1 | 3:1 |
| working badge label | 7.41:1 | 6.08:1 | 4.5:1 |
| working badge border | 7.41:1 | 6.08:1 | 3:1 |
| working status icon on bg-app | 10.29:1 | 6.47:1 | 3:1 |
| working status icon on bg-panel | 9.15:1 | 7.10:1 | 3:1 |
| working status icon on bg-raised | 7.93:1 | 6.03:1 | 3:1 |
| working status icon on bg-overlay | 7.06:1 | 6.78:1 | 3:1 |
| waiting badge label | 9.02:1 | 6.09:1 | 4.5:1 |
| waiting badge border | 9.02:1 | 6.09:1 | 3:1 |
| waiting status icon on bg-app | 12.24:1 | 6.24:1 | 3:1 |
| waiting status icon on bg-panel | 10.88:1 | 6.85:1 | 3:1 |
| waiting status icon on bg-raised | 9.43:1 | 5.82:1 | 3:1 |
| waiting status icon on bg-overlay | 8.40:1 | 6.54:1 | 3:1 |
| failed badge label | 7.80:1 | 6.16:1 | 4.5:1 |
| failed badge border | 7.80:1 | 6.16:1 | 3:1 |
| failed status icon on bg-app | 10.08:1 | 6.74:1 | 3:1 |
| failed status icon on bg-panel | 8.95:1 | 7.40:1 | 3:1 |
| failed status icon on bg-raised | 7.76:1 | 6.28:1 | 3:1 |
| failed status icon on bg-overlay | 6.91:1 | 7.06:1 | 3:1 |
| sleeping badge label | 7.82:1 | 6.64:1 | 4.5:1 |
| sleeping badge border | 7.82:1 | 6.64:1 | 3:1 |
| sleeping status icon on bg-app | 11.95:1 | 7.13:1 | 3:1 |
| sleeping status icon on bg-panel | 10.62:1 | 7.83:1 | 3:1 |
| sleeping status icon on bg-raised | 9.20:1 | 6.65:1 | 3:1 |
| sleeping status icon on bg-overlay | 8.20:1 | 7.47:1 | 3:1 |
| Input boundary on bg-app | 5.64:1 | 4.34:1 | 3:1 |
| Focus on bg-app | 10.63:1 | 5.01:1 | 3:1 |
| Input boundary on bg-panel | 5.01:1 | 4.76:1 | 3:1 |
| Focus on bg-panel | 9.44:1 | 5.50:1 | 3:1 |
| Input boundary on bg-raised | 4.35:1 | 4.04:1 | 3:1 |
| Focus on bg-raised | 8.18:1 | 4.67:1 | 3:1 |
| Input boundary on bg-overlay | 3.87:1 | 4.55:1 | 3:1 |
| Focus on bg-overlay | 7.29:1 | 5.25:1 | 3:1 |
| Terminal foreground | 16.10:1 | 14.72:1 | 4.5:1 |
| Terminal black (raw foreground) | 1.63:1 (runtime correction required) | 11.20:1 | 4.5:1 |
| Terminal red | 7.39:1 | 7.06:1 | 4.5:1 |
| Terminal green | 10.42:1 | 6.79:1 | 4.5:1 |
| Terminal yellow | 10.95:1 | 6.54:1 | 4.5:1 |
| Terminal blue | 8.84:1 | 6.78:1 | 4.5:1 |
| Terminal magenta | 8.59:1 | 6.49:1 | 4.5:1 |
| Terminal cyan | 10.04:1 | 5.93:1 | 4.5:1 |
| Terminal white | 12.58:1 | 6.05:1 | 4.5:1 |
| Terminal brightBlack (raw foreground) | 3.32:1 (runtime correction required) | 5.55:1 | 4.5:1 |
| Terminal brightRed | 10.18:1 | 7.41:1 | 4.5:1 |
| Terminal brightGreen | 13.23:1 | 7.27:1 | 4.5:1 |
| Terminal brightYellow | 13.69:1 | 7.39:1 | 4.5:1 |
| Terminal brightBlue | 11.80:1 | 8.06:1 | 4.5:1 |
| Terminal brightMagenta | 11.76:1 | 7.92:1 | 4.5:1 |
| Terminal brightCyan | 13.67:1 | 7.85:1 | 4.5:1 |
| Terminal brightWhite | 16.88:1 | 10.76:1 | 4.5:1 |
| Terminal cursor | 10.63:1 | 5.25:1 | 3:1 |
| Terminal cursor glyph | 10.63:1 | 5.25:1 | 4.5:1 |
| Terminal selection | 7.52:1 | 10.27:1 | 4.5:1 |

### ANSI neutral backgrounds (intentional foreground exceptions)

The preceding table reports raw literal colors, not estimated or measured runtime-adjusted colors. The two dark exceptions are retained by design. In the offline preview, black and brightBlack are shown as actual background swatches with accessible labels rather than low-contrast text. The label uses the default terminal foreground in dark mode and the default terminal background color in light mode. The following are the measured ratios for these pairs:

| Background slot | Dark: terminal foreground | Light: terminal background | Minimum |
|---|---:|---:|---:|
| black | 9.91:1 | 11.20:1 | 4.5:1 |
| brightBlack | 4.85:1 | 5.55:1 | 4.5:1 |

These are static contrast calculations. The actual xterm renderer, arbitrary ANSI combinations and live TUI sessions have not been tested in this package revision. The HTML preview does not implement xterm foreground correction.

## Reference integration documentation

- https://ui.shadcn.com/docs/theming
- https://ui.shadcn.com/docs/tailwind-v4
- https://tailwindcss.com/docs/functions-and-directives
- https://xtermjs.org/docs/api/terminal/interfaces/itheme/

- https://xtermjs.org/docs/api/terminal/interfaces/iterminaloptions/#minimumcontrastratio
