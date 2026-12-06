import { createHash, generateKeyPairSync, sign, type KeyObject } from 'node:crypto';
import { readFileSync } from 'node:fs';
import type { Page } from '@playwright/test';

/** Packages as `apex-plugin` writes them, signed with keys made for the run. The code is a stub: the browser mock runs nothing. */
export interface Publisher {
  privateKey: KeyObject;
  publicKey: Buffer;
}

export function publisher(): Publisher {
  const pair = generateKeyPairSync('ed25519');
  const jwk = pair.publicKey.export({ format: 'jwk' });
  return { privateKey: pair.privateKey, publicKey: Buffer.from(jwk.x!, 'base64url') };
}

const manifestFile = (plugin: string) => readFileSync(new URL(`../../plugins/${plugin}/plugin.toml`, import.meta.url), 'utf8');

/** The manifests of the example plugins in this repository. */
export const DEMO = () => manifestFile('example-market-data');
export const COINBASE = () => manifestFile('example-coinbase-market-data');

export function pack(manifest: string, signer?: Publisher): Buffer {
  const body = Buffer.from(manifest, 'utf8');
  const component = Buffer.concat([Buffer.from([0, 0x61, 0x73, 0x6d, 0x0d, 0, 0x01, 0]), Buffer.alloc(64)]);
  const lengths = Buffer.alloc(8);
  lengths.writeUInt32LE(body.length, 0);
  lengths.writeUInt32LE(component.length, 4);
  const signed = Buffer.concat([Buffer.from('APEXPKG1'), lengths, body, component]);
  if (!signer) return signed;
  const signature = sign(null, Buffer.concat([Buffer.from('apex-plugin/package/v1\0'), signed]), signer.privateKey);
  return Buffer.concat([signed, Buffer.from('APEXSIG1'), signer.publicKey, signature]);
}

export const sha256 = (bytes: Buffer) => createHash('sha256').update(bytes).digest('hex');

/** The data plugins, among the sources on the Connections screen. */
export async function openPlugins(page: Page) {
  await page.getByTestId('open-connections').click();
  await page.getByTestId('connections-tab-data').click();
  await page.getByTestId('plugins-section').scrollIntoViewIfNeeded();
}

export async function choose(page: Page, bytes: Buffer, name = 'plugin.apexplug') {
  await page.getByTestId('plugin-file').setInputFiles({ name, mimeType: 'application/octet-stream', buffer: bytes });
}

/** Chooses a file, gives the trust asked for and installs. */
export async function install(page: Page, bytes: Buffer) {
  await choose(page, bytes);
  const dialog = page.getByTestId('plugin-install');
  const trust = dialog.getByTestId('plugin-trust');
  await dialog.getByTestId('plugin-install-confirm').waitFor();
  if (await trust.count()) await trust.check();
  await dialog.getByTestId('plugin-install-confirm').click();
  await dialog.waitFor({ state: 'detached' });
}
