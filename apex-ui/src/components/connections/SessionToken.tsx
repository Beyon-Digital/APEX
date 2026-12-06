import React, { useState } from 'react';
import { clearBrokerSession, setBrokerSession, subscribeSymbols } from '../../lib/tauri';
import type { BrokerConnectionDto } from '../../lib/types';
import { useMarketStore } from '../../stores/marketStore';
import { Button } from '../ui/button';
import { Input } from '../ui/input';

const errorText = (err: unknown) => (err instanceof Error ? err.message : String(err));

const SESSION: Record<string, string> = { auth_required: 'needs a token', not_configured: 'not set up' };

/** A session token pasted for a broker that hands one out. It is sent once and not shown again. */
export const SessionToken: React.FC<{ connection: BrokerConnectionDto; onChanged: () => void | Promise<void> }> = ({ connection, onChanged }) => {
  const id = connection.broker_id;
  const label = connection.token_field_label || 'Session token';
  const [token, setToken] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const run = async (action: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await action();
      await onChanged();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  };
  const connect = () => run(async () => {
    await setBrokerSession(id, token.trim());
    setToken('');
    await subscribeSymbols(useMarketStore.getState().watchlist);
  });

  return (
    <div className="flex flex-col gap-2" data-testid={`broker-card-${id}`}>
      <p className="text-sm text-text-2">
        Session: {SESSION[connection.status] ?? connection.status.replace(/_/g, ' ')}.{' '}
        {connection.authenticated ? connection.message : `Paste the ${label} to connect.`}
      </p>
      <form className="flex flex-wrap items-end gap-2" onSubmit={(e) => { e.preventDefault(); if (token.trim()) void connect(); }}>
        <label className="flex min-w-0 flex-1 basis-48 flex-col gap-1 text-sm font-medium">
          {label}
          <Input size="compact" type="password" autoComplete="off" spellCheck={false} value={token} onChange={(e) => setToken(e.target.value)} className="font-normal" data-testid={`broker-token-${id}`} />
        </label>
        <Button size="compact" type="submit" disabled={busy || !token.trim()} data-testid={`broker-connect-${id}`}>{busy ? 'Working…' : 'Connect'}</Button>
        <Button size="compact" variant="ghost" disabled={busy || !connection.authenticated} onClick={() => void run(() => clearBrokerSession(id))} data-testid={`broker-disconnect-${id}`}>Disconnect</Button>
      </form>
      {error && <p role="alert" className="break-words text-sm text-danger" data-testid="broker-action-error">{error}</p>}
    </div>
  );
};
