import { Bot, Clock3, Folder, LayoutDashboard, Music2, Settings, TerminalSquare } from 'lucide-react';
import { useEffect, useState, type ReactNode } from 'react';
import { desktop, errorMessage, mediaApi, type NowPlaying } from './terminal-api';

export const destinations = {
  Overview: LayoutDashboard,
  Terminal: TerminalSquare,
  Projects: Folder,
  Focus: Clock3,
  Agents: Bot,
  Settings,
};

export type Destination = keyof typeof destinations;

const themes = ['System', 'Dark', 'Light'] as const;
type Theme = (typeof themes)[number];
const themeKey = 'devdeck.theme';

export function useTheme() {
  const [theme, setTheme] = useState<Theme>(() => {
    try {
      const stored = localStorage.getItem(themeKey);
      return themes.find(option => option === stored) ?? 'System';
    } catch {
      return 'System';
    }
  });
  const [saveError, setSaveError] = useState(false);

  useEffect(() => {
    document.documentElement.dataset.theme = theme.toLowerCase();
  }, [theme]);

  function chooseTheme(value: Theme) {
    setTheme(value);
    try {
      localStorage.setItem(themeKey, value);
      setSaveError(false);
    } catch {
      setSaveError(true);
    }
  }

  return { theme, chooseTheme, saveError };
}

export function Appearance({ theme, chooseTheme, saveError }: ReturnType<typeof useTheme>) {
  const [reducedMotion, setReducedMotion] = useState(() => matchMedia('(prefers-reduced-motion: reduce)').matches);

  useEffect(() => {
    const preference = matchMedia('(prefers-reduced-motion: reduce)');
    const update = () => setReducedMotion(preference.matches);
    preference.addEventListener('change', update);
    update();
    return () => preference.removeEventListener('change', update);
  }, []);

  return <section className="panel appearance" aria-labelledby="appearance-title">
    <h2 id="appearance-title">Appearance</h2>
    <fieldset>
      <legend>Theme</legend>
      <div className="theme-options">
        {themes.map(option => <label key={option}>
          <input type="radio" name="theme" value={option} checked={theme === option}
            onChange={() => chooseTheme(option)} /> {option}
        </label>)}
      </div>
    </fieldset>
    {saveError && <p role="alert">The theme could not be saved. It applies for this window only.</p>}
    <p className="muted">Reduced motion is {reducedMotion ? 'on' : 'off'}.</p>
  </section>;
}

const integrationDescriptions = {
  Focus: 'The focus timer is unavailable.',
  Agents: 'Agent management is unavailable.',
};

export function UnavailableView({ page }: { page: keyof typeof integrationDescriptions }) {
  return <div className="panel">
    <p className="state-label unavailable">{integrationDescriptions[page]}</p>
  </div>;
}

function DashboardCard({ title, icon: Icon, children }: {
  title: string;
  icon: typeof TerminalSquare;
  children: ReactNode;
}) {
  const id = title.toLowerCase().replaceAll(' ', '-');
  return <section className="panel dashboard-card" aria-labelledby={id}>
    <span className="summary-icon"><Icon aria-hidden="true" size={20} /></span>
    <div>
      <h2 id={id}>{title}</h2>
      {children}
    </div>
  </section>;
}

export function useNowPlaying(): { status: NowPlaying | null; error: string } {
  const [status, setStatus] = useState<NowPlaying | null>(desktop ? null : { kind: 'unavailable' });
  const [error, setError] = useState('');
  useEffect(() => {
    if (!desktop) return;
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    async function poll() {
      try {
        const next = await mediaApi.nowPlaying();
        if (cancelled) return;
        setStatus(next);
        setError('');
      } catch (failure) {
        if (cancelled) return;
        setError(errorMessage(failure) || 'Unable to read playback state.');
      }
      if (!cancelled) timer = setTimeout(() => void poll(), 2000);
    }
    void poll();
    return () => {
      cancelled = true;
      if (timer !== undefined) clearTimeout(timer);
    };
  }, []);
  return { status, error };
}

export function NowPlayingBody({ status, error }: { status: NowPlaying | null; error: string }) {
  if (error) return <div role="status">
    <p className="state-label failed">Error</p>
    <p className="muted">{error}</p>
  </div>;
  if (!status) return <div role="status"><p className="state-label loading">Loading playback state…</p></div>;
  if (status.kind === 'unavailable') return <div role="status">
    <p className="state-label unavailable">Unavailable</p>
    <p className="muted">Requires a desktop media connection.</p>
  </div>;
  if (!status.track) return <div role="status"><p className="state-label empty">No active player</p></div>;
  return <div role="status">
    <p><strong>{status.track.title || 'Untitled'}</strong></p>
    <p className="muted">{status.track.artist || 'Unknown artist'} · {status.track.player || 'Unknown player'} · {status.track.state}</p>
  </div>;
}

export function Dashboard({ terminals, nowPlaying }: { terminals: ReactNode; nowPlaying: ReactNode }) {
  return <div className="dashboard">
    <DashboardCard title="Active terminals" icon={TerminalSquare}>{terminals}</DashboardCard>
    <DashboardCard title="Recent projects" icon={Folder}>
      {desktop ? <p className="muted">Register or discover directories in Projects.</p> : <>
        <p className="state-label unavailable">Unavailable</p>
        <p className="muted">Requires project registration.</p>
      </>}
    </DashboardCard>
    <DashboardCard title="Focus state" icon={Clock3}>
      <p className="state-label unavailable">Unavailable</p>
      <p className="muted">Requires focus tracking.</p>
    </DashboardCard>
    <DashboardCard title="Now playing" icon={Music2}>{nowPlaying}</DashboardCard>
  </div>;
}
