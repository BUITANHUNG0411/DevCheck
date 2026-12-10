---
paths:
  - "apps/desktop/src/**/*.tsx"
  - "apps/desktop/src/**/*.css"
  - "apps/desktop/components.json"
---

# Frontend design system

Source of truth: `apps/desktop/src/styles/design-system/README.md` (tokens), `src/assets/icons/README.md` and `src/assets/mascots/README.md`. Read the README section you need before styling.

## Colours: semantic tokens only

```tsx
// Do
<div className="bg-card text-card-foreground border border-border rounded-lg p-4" />
<span className="text-muted-foreground text-2xs" />
// Don't
<div style={{ background: '#17262C' }} />          // literal hex
<div className="bg-[#17262C] p-[13px]" />          // arbitrary literal utilities
<span className="text-white/60" />                 // opacity to fake muted text
<div className="dark:bg-slate-900" />              // per-theme overrides; tokens already switch
```

- Status colour is only for its own status: `bg-[var(--status-waiting-bg)] text-[var(--status-waiting-fg)]` (or the `StatusBadge` component). Raw `--status-*` and `--palette-*` are only for small decorative dots and must be paired with a word.
- Danger actions use `bg-destructive text-destructive-foreground hover:bg-destructive-hover`, never a status colour.
- shadcn recipes: replace `hover:bg-primary/90` with `hover:bg-primary-hover`. No `hsl(var(--…))`.

## Size, spacing, type

- Text sizes come from the scale only (`text-2xs` … `text-xl`, 11–20 px). The single exception is the metric big number, which uses the `StatCard` class defined once in `StatCard.tsx` and nowhere else.
- Spacing comes in 4 px steps (`p-1`…`p-16`, `gap-3`). Radii are `rounded-sm|md|lg` (4/6/8). Layout widths use `w-sidebar`, `h-header` and `h-statusbar`, or `var(--…)`.

```tsx
// Do
<aside className="w-sidebar" />    <footer className="h-statusbar" />
// Don't
<aside style={{ width: 208 }} />   <footer className="h-[24px]" />
```

## Icons and mascots

- Domain icons go through `<Icon name="machine-cpu" />` and mascots through `<MascotStatus role="watchdog" state="done" size={64} />`. Never import an SVG file directly in a feature component, and never copy SVG markup inline.
- lucide-react is only for generic chrome (chevron, x, refresh, external-link). Never use it for a status, a role, music, machine or git.
- Never recolour mascots with filters. Never add animation to mascots or icons; mascots animate themselves and respect reduced motion.

## Theme

- The theme is only `data-theme` on `<html>`, set by `Providers` from the UI store. Never set `data-theme` on a component and never read `prefers-color-scheme` in a component.
- Portals (tooltips, dialogs) mount inside `document.body` under the themed `<html>`. Nothing extra is needed. Never create a second themed root.

## Changing tokens

You may not add, rename or change a token without the owner's approval. If a design needs a value that has no token, stop and report it.
