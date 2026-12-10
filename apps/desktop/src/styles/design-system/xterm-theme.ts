import type { ITheme, ITerminalOptions } from "@xterm/xterm";

// Fixed RGB defaults. The host selects the theme and updates terminal.options.theme.
export const darkTheme = {
  "background": "#101B20",
  "foreground": "#EFF7F7",
  "cursor": "#60DDD0",
  "cursorAccent": "#101B20",
  "selectionBackground": "#305B60",
  "selectionForeground": "#FFFFFF",
  "selectionInactiveBackground": "#305B60",
  "black": "#304047",
  "red": "#FF8389",
  "green": "#75DCA0",
  "yellow": "#F6C56F",
  "blue": "#92B9FF",
  "magenta": "#D6A4E5",
  "cyan": "#52D8CB",
  "white": "#D0DDDF",
  "brightBlack": "#5B6F76",
  "brightRed": "#FFB1B5",
  "brightGreen": "#A8F0BE",
  "brightYellow": "#FFE0A1",
  "brightBlue": "#BED5FF",
  "brightMagenta": "#EBC8F5",
  "brightCyan": "#9CF3E8",
  "brightWhite": "#F6FCFC"
} satisfies ITheme;

export const lightTheme = {
  "background": "#F8FAFA",
  "foreground": "#16272D",
  "cursor": "#08766C",
  "cursorAccent": "#F8FAFA",
  "selectionBackground": "#C5E7E3",
  "selectionForeground": "#123334",
  "selectionInactiveBackground": "#C5E7E3",
  "black": "#263B43",
  "red": "#A12632",
  "green": "#176537",
  "yellow": "#805000",
  "blue": "#2456A6",
  "magenta": "#80428E",
  "cyan": "#086D63",
  "white": "#4D636B",
  "brightBlack": "#526970",
  "brightRed": "#9A2636",
  "brightGreen": "#116039",
  "brightYellow": "#774800",
  "brightBlue": "#234B91",
  "brightMagenta": "#71367E",
  "brightCyan": "#075950",
  "brightWhite": "#263E47"
} satisfies ITheme;

export const terminalThemes = { dark: darkTheme, light: lightTheme } as const;

// Keep ANSI black/brightBlack dark for TUI background cells.
// Adjust rendered foreground contrast without changing the palette background colors.
// Pass these options to every Terminal instance (not to ITheme).
export const terminalAccessibilityOptions = {
  minimumContrastRatio: 4.5,
} satisfies Partial<ITerminalOptions>;
