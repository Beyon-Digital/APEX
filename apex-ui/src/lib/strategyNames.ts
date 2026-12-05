// A new name for a strategy file. The desktop app applies the same rule
// (apex-tauri/src/commands/strategy_manage.rs); this one answers while the user types.

const MAX_NAME = 64;

const stemOf = (name: string) => {
  const trimmed = name.trim();
  return trimmed.endsWith('.py') ? trimmed.slice(0, -3) : trimmed;
};

/** Why `name` cannot be used, or `null`. A name is never a path, so it cannot leave its folder. */
export function strategyNameError(name: string): string | null {
  const stem = stemOf(name);
  if (!stem) return 'Enter a name';
  if (stem.length > MAX_NAME) return `A name has at most ${MAX_NAME} characters`;
  if (stem.startsWith('-') || !/^[A-Za-z0-9_-]+$/.test(stem)) {
    return 'Use letters, digits, _ and - only, not starting with -; folders cannot be named here';
  }
  return null;
}

/** The file name `name` stands for. */
export const strategyFileName = (name: string) => `${stemOf(name)}.py`;

/** A strategy path spelled with its folder, however it was given. */
export function strategyId(path: string): string {
  const trimmed = path.trim().replace(/^\.\//, '');
  return trimmed.startsWith('strategies/') ? trimmed : `strategies/${trimmed}`;
}
