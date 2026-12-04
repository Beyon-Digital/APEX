import { getAppSettings } from './tauri';

type ThemeSetting = 'system' | 'light' | 'dark';

let setting: ThemeSetting = 'system';
let watching = false;

const prefersDark = () => window.matchMedia('(prefers-color-scheme: dark)');

function paint() {
  const dark = setting === 'dark' || (setting === 'system' && prefersDark().matches);
  const el = document.documentElement;
  el.classList.toggle('dark', dark);
  el.dataset.theme = dark ? 'dark' : 'light';
}

/** Apply the theme setting. Older settings files say "terminal", which is now plain dark. */
export function applyAppearance(theme?: string) {
  setting = theme === 'light' ? 'light' : theme === 'dark' || theme === 'terminal' ? 'dark' : 'system';
  if (!watching) {
    prefersDark().addEventListener('change', paint);
    watching = true;
  }
  paint();
}

/** Load the saved appearance and apply it. */
export async function syncAppearance() {
  try {
    const settings = await getAppSettings();
    applyAppearance(settings.appearance.theme);
  } catch {
    // the system theme stays
  }
}
