export type Pane = 0 | 1;
export type PaneIds = [string | null, string | null];
export const PANES = [0, 1] as const;

export function selectSession(paneIds: PaneIds, focusedPane: Pane, id: string) {
  const existing = PANES.find(pane => paneIds[pane] === id);
  if (existing !== undefined) return { paneIds, focusedPane: existing };

  const next: PaneIds = [...paneIds];
  next[focusedPane] = id;
  return { paneIds: next, focusedPane };
}
