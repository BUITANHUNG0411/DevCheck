import type { Config } from "tailwindcss";

// Tailwind 3 preset; use tailwind.theme.css for Tailwind 4.
// Theme switching is attribute-based; semantic utilities need no dark: prefix.
const preset = {
  "content": [],
  "theme": {
    "colors": {
      "bg-app": "var(--bg-app)",
      "bg-panel": "var(--bg-panel)",
      "bg-raised": "var(--bg-raised)",
      "bg-overlay": "var(--bg-overlay)",
      "border-subtle": "var(--border-subtle)",
      "border-strong": "var(--border-strong)",
      "text-primary": "var(--text-primary)",
      "text-secondary": "var(--text-secondary)",
      "text-muted": "var(--text-muted)",
      "text-inverse": "var(--text-inverse)",
      "accent-soft": "var(--accent-soft)",
      "accent-soft-foreground": "var(--accent-soft-foreground)",
      "danger": "var(--danger)",
      "danger-hover": "var(--danger-hover)",
      "danger-active": "var(--danger-active)",
      "danger-foreground": "var(--danger-foreground)",
      "focus-ring": "var(--focus-ring)",
      "selection-bg": "var(--selection-bg)",
      "selection-fg": "var(--selection-fg)",
      "shadow-color": "var(--shadow-color)",
      "scrim": "var(--scrim)",
      "status-done": "var(--status-done)",
      "status-done-bg": "var(--status-done-bg)",
      "status-done-fg": "var(--status-done-fg)",
      "status-working": "var(--status-working)",
      "status-working-bg": "var(--status-working-bg)",
      "status-working-fg": "var(--status-working-fg)",
      "status-waiting": "var(--status-waiting)",
      "status-waiting-bg": "var(--status-waiting-bg)",
      "status-waiting-fg": "var(--status-waiting-fg)",
      "status-failed": "var(--status-failed)",
      "status-failed-bg": "var(--status-failed-bg)",
      "status-failed-fg": "var(--status-failed-fg)",
      "status-sleeping": "var(--status-sleeping)",
      "status-sleeping-bg": "var(--status-sleeping-bg)",
      "status-sleeping-fg": "var(--status-sleeping-fg)",
      "terminal-background": "var(--terminal-background)",
      "terminal-foreground": "var(--terminal-foreground)",
      "terminal-cursor": "var(--terminal-cursor)",
      "terminal-cursor-accent": "var(--terminal-cursor-accent)",
      "terminal-selection-background": "var(--terminal-selection-background)",
      "terminal-selection-foreground": "var(--terminal-selection-foreground)",
      "terminal-selection-inactive-background": "var(--terminal-selection-inactive-background)",
      "terminal-black": "var(--terminal-black)",
      "terminal-red": "var(--terminal-red)",
      "terminal-green": "var(--terminal-green)",
      "terminal-yellow": "var(--terminal-yellow)",
      "terminal-blue": "var(--terminal-blue)",
      "terminal-magenta": "var(--terminal-magenta)",
      "terminal-cyan": "var(--terminal-cyan)",
      "terminal-white": "var(--terminal-white)",
      "terminal-bright-black": "var(--terminal-bright-black)",
      "terminal-bright-red": "var(--terminal-bright-red)",
      "terminal-bright-green": "var(--terminal-bright-green)",
      "terminal-bright-yellow": "var(--terminal-bright-yellow)",
      "terminal-bright-blue": "var(--terminal-bright-blue)",
      "terminal-bright-magenta": "var(--terminal-bright-magenta)",
      "terminal-bright-cyan": "var(--terminal-bright-cyan)",
      "terminal-bright-white": "var(--terminal-bright-white)",
      "action-accent": "var(--action-accent)",
      "action-accent-hover": "var(--action-accent-hover)",
      "action-accent-active": "var(--action-accent-active)",
      "action-accent-foreground": "var(--action-accent-foreground)",
      "background": "var(--background)",
      "foreground": "var(--foreground)",
      "card": "var(--card)",
      "card-foreground": "var(--card-foreground)",
      "popover": "var(--popover)",
      "popover-foreground": "var(--popover-foreground)",
      "primary": "var(--primary)",
      "primary-foreground": "var(--primary-foreground)",
      "primary-hover": "var(--primary-hover)",
      "primary-active": "var(--primary-active)",
      "secondary": "var(--secondary)",
      "secondary-foreground": "var(--secondary-foreground)",
      "muted": "var(--muted)",
      "muted-foreground": "var(--muted-foreground)",
      "destructive": "var(--destructive)",
      "destructive-foreground": "var(--destructive-foreground)",
      "destructive-hover": "var(--destructive-hover)",
      "destructive-active": "var(--destructive-active)",
      "border": "var(--border)",
      "input": "var(--input)",
      "ring": "var(--ring)",
      "sidebar": "var(--sidebar)",
      "sidebar-foreground": "var(--sidebar-foreground)",
      "sidebar-primary": "var(--sidebar-primary)",
      "sidebar-primary-foreground": "var(--sidebar-primary-foreground)",
      "sidebar-accent": "var(--sidebar-accent)",
      "sidebar-accent-foreground": "var(--sidebar-accent-foreground)",
      "sidebar-border": "var(--sidebar-border)",
      "sidebar-ring": "var(--sidebar-ring)",
      "accent": "var(--accent)",
      "accent-foreground": "var(--accent-foreground)",
      "palette-shell": "var(--palette-shell)",
      "palette-accent": "var(--palette-accent)",
      "palette-tool": "var(--palette-tool)",
      "palette-done": "var(--palette-done)",
      "palette-working": "var(--palette-working)",
      "palette-waiting": "var(--palette-waiting)",
      "palette-failed": "var(--palette-failed)",
      "palette-sleeping": "var(--palette-sleeping)",
      "transparent": "transparent",
      "current": "currentColor",
      "inherit": "inherit"
    },
    "spacing": {
      "0": "var(--space-0)",
      "1": "var(--space-1)",
      "2": "var(--space-2)",
      "3": "var(--space-3)",
      "4": "var(--space-4)",
      "5": "var(--space-5)",
      "6": "var(--space-6)",
      "7": "var(--space-7)",
      "8": "var(--space-8)",
      "9": "var(--space-9)",
      "10": "var(--space-10)",
      "11": "var(--space-11)",
      "12": "var(--space-12)",
      "13": "var(--space-13)",
      "14": "var(--space-14)",
      "15": "var(--space-15)",
      "16": "var(--space-16)",
      "sidebar": "var(--sidebar-width)",
      "sidebar-collapsed": "var(--sidebar-collapsed-width)",
      "header": "var(--header-height)",
      "statusbar": "var(--statusbar-height)",
      "control": "var(--control-height)",
      "mascot": "var(--mascot-size)"
    },
    "borderRadius": {
      "none": "0",
      "sm": "var(--radius-sm)",
      "md": "var(--radius-md)",
      "lg": "var(--radius-lg)",
      "DEFAULT": "var(--radius-md)"
    },
    "borderWidth": {
      "0": "0",
      "DEFAULT": "var(--border-width)",
      "1": "var(--border-width)",
      "2": "var(--border-width-strong)"
    },
    "ringWidth": {
      "0": "0",
      "DEFAULT": "var(--focus-width)",
      "2": "var(--focus-width)"
    },
    "ringOffsetWidth": {
      "0": "0",
      "2": "var(--focus-offset)"
    },
    "boxShadow": {
      "none": "none",
      "sm": "var(--shadow-sm)",
      "md": "var(--shadow-md)",
      "DEFAULT": "var(--shadow-sm)"
    },
    "zIndex": {
      "base": "var(--z-base)",
      "sticky": "var(--z-sticky)",
      "dropdown": "var(--z-dropdown)",
      "overlay": "var(--z-overlay)",
      "modal": "var(--z-modal)",
      "toast": "var(--z-toast)",
      "tooltip": "var(--z-tooltip)"
    },
    "transitionDuration": {
      "fast": "var(--motion-fast)",
      "normal": "var(--motion-normal)",
      "slow": "var(--motion-slow)"
    },
    "transitionTimingFunction": {
      "DEFAULT": "var(--motion-ease)",
      "mission": "var(--motion-ease)"
    },
    "fontFamily": {
      "sans": [
        "var(--font-ui)"
      ],
      "mono": [
        "var(--font-mono)"
      ]
    },
    "fontWeight": {
      "normal": "var(--font-weight-normal)",
      "medium": "var(--font-weight-medium)",
      "semibold": "var(--font-weight-semibold)",
      "bold": "var(--font-weight-bold)"
    },
    "lineHeight": {
      "tight": "var(--line-height-tight)",
      "normal": "var(--line-height-normal)",
      "relaxed": "var(--line-height-relaxed)",
      "2xs": "var(--line-height-2xs)",
      "xs": "var(--line-height-xs)",
      "sm": "var(--line-height-sm)",
      "base": "var(--line-height-base)",
      "md": "var(--line-height-md)",
      "lg": "var(--line-height-lg)",
      "xl": "var(--line-height-xl)"
    },
    "fontSize": {
      "2xs": [
        "var(--font-size-2xs)",
        {
          "lineHeight": "var(--line-height-2xs)"
        }
      ],
      "xs": [
        "var(--font-size-xs)",
        {
          "lineHeight": "var(--line-height-xs)"
        }
      ],
      "sm": [
        "var(--font-size-sm)",
        {
          "lineHeight": "var(--line-height-sm)"
        }
      ],
      "base": [
        "var(--font-size-base)",
        {
          "lineHeight": "var(--line-height-base)"
        }
      ],
      "md": [
        "var(--font-size-md)",
        {
          "lineHeight": "var(--line-height-md)"
        }
      ],
      "lg": [
        "var(--font-size-lg)",
        {
          "lineHeight": "var(--line-height-lg)"
        }
      ],
      "xl": [
        "var(--font-size-xl)",
        {
          "lineHeight": "var(--line-height-xl)"
        }
      ]
    }
  }
} satisfies Config;

export default preset;
