---
paths:
  - "apps/desktop/src/**/*.tsx"
  - "apps/desktop/tests/**"
---

# Frontend accessibility

Each task's acceptance list must stay true for every changed view.

## Structure

- Each page has exactly one `<h1>`, which gets focus on navigation (the existing shell behaviour). Each card is a `<section aria-labelledby={headingId}>` with an `<h2>`, even when it is styled as a small label.
- Use real elements: `<button>` for actions, `<a href>` or router links for navigation, `<input>` with `<label>`.

```tsx
// Do
<button type="button" onClick={retry}>Retry</button>
// Don't
<div onClick={retry} className="cursor-pointer">Retry</div>
<span role="button">Retry</span>
```

## Names and status

- Icon-only buttons need `aria-label`. Decorative icons and mascots get `aria-hidden` / `alt=""`.
- Status is never shown by colour alone: a dot needs a word next to it or a legend in words, and badges show the word.

```tsx
// Do
<StatusBadge status="waiting" />                  // renders "waiting"
<span className="dot bg-[var(--status-waiting)]" aria-hidden /> <span>not pushed</span>
// Don't
<span className="dot bg-[var(--status-waiting)]" />   // meaning only in colour
```

- Unknown values: the visible `—` carries the hidden text `unknown` (`ValueOrUnknown` does this).

## Charts

- A sparkline or bar chart has `role="img"` and an `aria-label` that summarises the range and its first and last values (spec §3). The same numbers also appear as text on the card.
- Hover readouts must also work with the keyboard: the chart is focusable, Left/Right move the point and Escape clears it.

## Keyboard and focus

- Everything works with the keyboard alone. The focus ring is the token `ring-ring` with an offset, and it is never removed (`outline-none` only together with a `focus-visible:ring-*` replacement).
- Grouped toggles (range switch) use `role="group"` and `aria-pressed`, and arrow keys move between them.
- When an item disappears (a decision is sent), move focus to the next item or to the empty-state heading.
- Targets are at least 32 px high and 44 px wide for buttons.

## Live updates

- Values that refresh every 2 s are **not** live regions. Only errors use `role="alert"`, and the status bar uses `aria-live="off"`.

## Motion

- Use only the motion tokens (`duration-fast`, etc.), which reduced motion sets to 0. Add no looping animation of your own. Tests run once with `reducedMotion: 'reduce'`.

## Verify

Check the changed views in dark and light at 360 px and 1440 px. Do a keyboard-only pass. Playwright asserts names and roles with `getByRole`, not CSS selectors.
