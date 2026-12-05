// Design rules from the shared spec, held as a ratchet: files that predate it may keep what
// they have, nothing may add more, and a file that improves must lower its allowance.
//
//   bun run check:design              check
//   bun run check:design -- --update  record improvements (never raises an allowance)
import { existsSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join, relative } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const ROOT = fileURLToPath(new URL('..', import.meta.url));
const BASELINE = join(ROOT, 'scripts', 'design-baseline.json');
const KINDS = ['hex', 'arbitrary', 'uppercase', 'rawControl', 'accentTint'];

const HINTS = {
  hex: 'use a colour token from src/theme/tokens.css',
  arbitrary: 'use the spacing, type and colour scales instead of an arbitrary value',
  uppercase: 'sentence case only',
  rawControl: 'use the shared controls in src/components/ui',
  accentTint: 'accent text on a tinted accent fill is unreadable: use bg-surface-2',
};

const count = (text, pattern) => text.match(pattern)?.length ?? 0;

/** What one source file does that the spec does not allow. */
export function countSource(path, text) {
  const shared = path.startsWith('src/components/ui/');
  return {
    hex: count(text, /#[0-9a-fA-F]{3,8}\b/g),
    arbitrary: count(text, /(?<![\w-])[a-z]+(?:-[a-z]+)*-\[(?:#|\d|var\()[^\]]*\]/g),
    uppercase: count(text, /\buppercase\b/g),
    rawControl: shared ? 0 : count(text, /<(?:button|input|select|textarea)\b/g),
    accentTint: text.split('\n').filter((line) => /(?<![:\w-])bg-accent\/(?:5|10|15|20)\b/.test(line) && /\btext-accent\b/.test(line)).length,
  };
}

/** Where `found` is worse than the allowance, and where it is now better than it. */
export function compare(baseline, found) {
  const worse = [];
  const better = [];
  for (const path of [...new Set([...Object.keys(baseline), ...Object.keys(found)])].sort()) {
    for (const kind of KINDS) {
      const allowed = baseline[path]?.[kind] ?? 0;
      const now = found[path]?.[kind] ?? 0;
      if (now > allowed) worse.push(`${path}: ${kind} ${now}, allowed ${allowed}`);
      if (now < allowed) better.push(`${path}: ${kind} ${now}, allowed ${allowed}`);
    }
  }
  return { worse, better };
}

function scan() {
  const found = {};
  const walk = (dir) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const full = join(dir, entry.name);
      if (entry.isDirectory()) walk(full);
      else if (/\.tsx?$/.test(entry.name)) {
        const path = relative(ROOT, full).split('\\').join('/');
        const counts = countSource(path, readFileSync(full, 'utf8'));
        if (KINDS.some((kind) => counts[kind] > 0)) found[path] = counts;
      }
    }
  };
  walk(join(ROOT, 'src'));
  return Object.fromEntries(Object.entries(found).sort(([a], [b]) => a.localeCompare(b)));
}

function write(found) {
  // Zeroes are left out, so the file reads as the list of what remains.
  const trimmed = Object.fromEntries(Object.entries(found).map(([path, counts]) => [
    path, Object.fromEntries(Object.entries(counts).filter(([, n]) => n > 0)),
  ]));
  writeFileSync(BASELINE, `${JSON.stringify(trimmed, null, 2)}\n`);
}

function main() {
  const found = scan();
  const update = process.argv.includes('--update');
  if (!existsSync(BASELINE)) {
    if (!update) throw new Error('No allowance file yet. Run: bun run check:design -- --update');
    write(found);
    console.log(`Recorded the allowance for ${Object.keys(found).length} files.`);
    return 0;
  }
  const { worse, better } = compare(JSON.parse(readFileSync(BASELINE, 'utf8')), found);
  if (worse.length) {
    console.error('New off-spec styling:');
    for (const line of worse) console.error(`  ${line}  (${HINTS[line.split(': ')[1].split(' ')[0]]})`);
    return 1;
  }
  if (better.length) {
    if (update) {
      write(found);
      console.log(`Lowered the allowance in ${better.length} places.`);
      return 0;
    }
    console.error('Improved. Record it with: bun run check:design -- --update');
    for (const line of better) console.error(`  ${line}`);
    return 1;
  }
  console.log(`Design rules held: ${Object.keys(found).length} files still carry an allowance.`);
  return 0;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  process.exit(main());
}
