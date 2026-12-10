# DevDeck mascot pack — terminal

This archive contains 24 SVG mascot files for DevDeck.

## Included files
- 4 characters: lead, coder, reviewer, watchdog
- 6 states each: idle, working, waiting, failed, done, sleeping
- `preview.html` for quick review on light and dark backgrounds at 32px and 128px

## Technical notes
- Pure SVG, `viewBox="0 0 128 128"`
- No raster images, external fonts, or JavaScript
- Every visible shape includes literal `fill` and `stroke` defaults for thumbnail renderers that ignore CSS
- CSS variables are kept as an override layer inside `@supports (fill: var(--bot-color))`
- Animation is CSS-only and wrapped in `@media (prefers-reduced-motion: no-preference)`
- Status colors are used only as small status badges

## Default palette name
- `terminal`
- base shell: `#304047`
- accent: `#14B8A6`
- tool: `#C4D4D5`

## Fixed status colors
- done: `#22C55E`
- working: `#3B82F6`
- waiting: `#F59E0B`
- failed: `#EF4444`
- sleeping: `#9CA3AF`

## CSS variables
- `--bot-color`
- `--bot-accent`
- `--bot-tool`
- `--bot-visor`
- `--bot-eye`
- `--bot-outline`
- `--bot-rim`
