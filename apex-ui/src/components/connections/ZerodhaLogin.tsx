import React, { useState } from 'react';
import { clearBrokerSession, openExternalUrl, subscribeSymbols, zerodhaLogin, zerodhaLoginUrl } from '../../lib/tauri';
import type { BrokerConnectionDto, VaultStatus } from '../../lib/types';
import { useMarketStore } from '../../stores/marketStore';
import { Button } from '../ui/button';
import { Input } from '../ui/input';

const errorText = (err: unknown) => (err instanceof Error ? err.message : String(err));

interface Props {
  /** The API key and secret are saved. */
  ready: boolean;
  vault: VaultStatus | null;
  connection?: BrokerConnectionDto;
  onChanged: () => void | Promise<void>;
}

/** Kite's daily login: open its page, paste the address it sends you back to. */
export const ZerodhaLogin: React.FC<Props> = ({ ready, vault, connection, onChanged }) => {
  const [url, setUrl] = useState<string | null>(null);
  const [requestToken, setRequestToken] = useState('');
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<{ ok: boolean; text: string } | null>(null);

  const run = async (action: () => Promise<string | null>) => {
    setBusy(true);
    setNotice(null);
    try {
      const done = await action();
      if (done) setNotice({ ok: true, text: done });
    } catch (err) {
      setNotice({ ok: false, text: errorText(err) });
    } finally {
      setBusy(false);
    }
  };
  const openLogin = () => run(async () => {
    const loginUrl = await zerodhaLoginUrl();
    setUrl(loginUrl);
    await openExternalUrl(loginUrl);
    return null;
  });
  const connect = () => run(async () => {
    await zerodhaLogin(requestToken.trim());
    setRequestToken('');
    await subscribeSymbols(useMarketStore.getState().watchlist);
    await onChanged();
    return 'Logged in to Zerodha. The token is valid until about 06:00 IST tomorrow.';
  });
  const disconnect = () => run(async () => {
    await clearBrokerSession('zerodha');
    await onChanged();
    return null;
  });

  return (
    <div className="flex max-w-reading flex-col gap-2" data-testid="zerodha-login">
      <h3 className="text-sm font-semibold">Daily login</h3>
      {vault !== 'unlocked' ? (
        <p className="text-sm text-text-2">{vault === 'uninitialized' ? 'Log in once there is a vault holding the API key and secret.' : 'Log in once the vault is unlocked.'}</p>
      ) : !ready ? (
        <p className="text-sm text-text-2">Save the API key and secret first, then log in here.</p>
      ) : (
        <>
          <ol className="list-decimal pl-4 text-sm text-text-2">
            <li>Open the Kite login page and sign in.</li>
            <li>Copy the whole address you are sent back to. It contains <code className="font-mono">request_token</code>.</li>
            <li>Paste it below and connect.</li>
          </ol>
          <div className="flex flex-wrap gap-2">
            <Button size="compact" onClick={() => void openLogin()} disabled={busy} data-testid="zerodha-open-login">Open Kite login</Button>
            {url && <Button size="compact" variant="ghost" onClick={() => void navigator.clipboard?.writeText(url)}>Copy address</Button>}
            {connection?.authenticated && <Button size="compact" variant="ghost" onClick={() => void disconnect()} disabled={busy} data-testid="zerodha-disconnect">Log out</Button>}
          </div>
          {url && <p className="break-all font-mono text-xs text-text-2" data-testid="zerodha-login-url">{url}</p>}
          <form className="flex flex-wrap items-end gap-2" onSubmit={(e) => { e.preventDefault(); if (requestToken.trim()) void connect(); }}>
            <label className="flex min-w-0 flex-1 basis-64 flex-col gap-1 text-sm font-medium">
              Redirect address or request token
              <Input size="compact" value={requestToken} onChange={(e) => setRequestToken(e.target.value)} autoComplete="off" spellCheck={false} className="font-mono font-normal" data-testid="zerodha-request-token" />
            </label>
            <Button size="compact" type="submit" disabled={busy || !requestToken.trim()} data-testid="zerodha-connect">{busy ? 'Working…' : 'Connect'}</Button>
          </form>
        </>
      )}
      {notice && <p role={notice.ok ? 'status' : 'alert'} className={notice.ok ? 'text-sm text-success' : 'break-words text-sm text-danger'} data-testid="zerodha-login-notice">{notice.text}</p>}
    </div>
  );
};
