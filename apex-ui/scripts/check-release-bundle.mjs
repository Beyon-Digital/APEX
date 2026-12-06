// Fails when the browser mock or its test hooks are part of the production bundle: the desktop
// app must never be able to place a pretend order or expose a hook that places one.
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';

const assets = new URL('../dist/assets/', import.meta.url).pathname;
const markers = ['__apexMock', '__ipcLog', '__mockFaults', '__mockCapabilityPatch', '__mockVaultStart', '__mockHealthPatch', 'setMockOrders', 'setMockSessions', 'setMockOrderBook', 'fireAlert', 'instruments are not mapped', '[mock]', 'wrong-passphrase', 'writeStrategyAsCopilot', 'Browser-mode mock backtest', 'Sensex, Nifty', 'mock request failed', 'patchMockPlugin', 'Refused to install a package'];
const found = readdirSync(assets)
  .filter((file) => file.endsWith('.js'))
  .flatMap((file) => {
    const text = readFileSync(join(assets, file), 'utf8');
    return markers.filter((marker) => text.includes(marker)).map((marker) => `${file}: ${marker}`);
  });

if (found.length > 0) {
  console.error(`Test-only code is in the production bundle:\n  ${found.join('\n  ')}`);
  process.exit(1);
}
console.log('Production bundle contains no mock code.');
