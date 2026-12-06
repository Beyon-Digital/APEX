import React, { useState } from 'react';
import { Radio, RefreshCw } from 'lucide-react';
import { brokerAccess } from '../../lib/brokerAccess';
import type { AdapterCapabilities, AdapterHealthDto } from '../../lib/types';
import { useBrokerStore } from '../../stores/brokerStore';
import { useCapabilities } from '../../stores/capabilityStore';
import { useLiveStore } from '../../stores/liveStore';
import { ConfirmDialog } from '../app/ConfirmDialog';
import { StatusLabel } from '../app/StatusLabel';
import { Button } from '../ui/button';
import { Select } from '../ui/select';
import { AdapterRow } from './AdapterRow';
import { SessionToken } from './SessionToken';
import { brokerState, hasSaved } from './status';
import type { Adapters } from './useAdapters';
import { ZerodhaLogin } from './ZerodhaLogin';

interface Props {
  adapters: Adapters;
  health: AdapterHealthDto[] | null;
}

/** What the registry says may take orders. Everything else is listed with its reason. */
const takesOrders = (adapter: AdapterCapabilities) => adapter.execution !== null && (adapter.execution.simulated || adapter.live_order_entry.allowed);

/** The account the order ticket and command bar use. Moving to a live one is asked about first. */
const AccountChoice: React.FC<{ adapters: Adapters }> = ({ adapters }) => {
  const capabilities = useCapabilities();
  const connections = useBrokerStore((s) => s.connections);
  const activeId = useBrokerStore((s) => s.activeBrokerId);
  const setActive = useBrokerStore((s) => s.setActiveBrokerId);
  const live = useLiveStore();
  const [asking, setAsking] = useState<string | null>(null);

  const eligible = capabilities.capabilities.filter(takesOrders);
  const current = brokerAccess(activeId, connections, capabilities);
  const unusable = (adapter: AdapterCapabilities) => {
    if (brokerAccess(adapter.id, connections, capabilities).blocked) return 'cannot take orders';
    if (adapter.execution?.simulated) return null;
    if (adapters.vault !== null && adapters.vault !== 'unlocked') return 'needs the vault';
    return connections.some((c) => c.broker_id === adapter.id && c.execution_available) ? null : 'not set up';
  };
  const choose = (id: string) => {
    // Anything not known to be simulated is treated as live.
    if (brokerAccess(id, connections, capabilities).live) setAsking(id);
    else setActive(id);
  };
  const question = asking ? brokerAccess(asking, connections, capabilities) : null;

  return (
    <section aria-labelledby="account-title" className="flex max-w-reading flex-col gap-2">
      <h2 id="account-title" className="text-xl font-semibold">Account for new orders</h2>
      {/* Focused first, so that a question about the choice gives focus back here. */}
      <Select value={activeId} onChange={(e) => { e.currentTarget.focus(); choose(e.target.value); }} aria-labelledby="account-title" aria-describedby="account-help" data-testid="active-broker-select">
        {eligible.map((adapter) => {
          const reason = unusable(adapter);
          const kind = adapter.execution?.simulated ? 'simulated' : 'live';
          return <option key={adapter.id} value={adapter.id} disabled={reason !== null}>{adapter.display_name} ({reason ? `${kind}, ${reason}` : kind})</option>;
        })}
        {!eligible.some((a) => a.id === activeId) && <option value={activeId} disabled>{current.name} (cannot take orders)</option>}
      </Select>
      {current.live && !current.blocked && (
        <p className="flex items-center gap-2 text-sm font-semibold text-danger" data-testid="orders-live-account">
          <Radio size={16} strokeWidth={1.5} aria-hidden="true" className="shrink-0" />
          Live: {current.name}. {live.known && live.status.armed ? 'Armed.' : 'Not armed.'}
        </p>
      )}
      <p id="account-help" className="text-sm text-text-2">
        Used by the order ticket and command bar. APEX goes back to Paper if the account stops being available, such as while the vault is locked.
      </p>
      {current.blocked && !eligible.some((a) => a.id === activeId) && <p role="status" className="break-words text-sm text-danger">{current.blocked}</p>}
      <ConfirmDialog
        open={question !== null}
        onOpenChange={(open) => { if (!open) setAsking(null); }}
        title={`Use ${question?.name} for new orders?`}
        description={(
          <>
            <p>The order ticket and command bar will send to your live {question?.name} account.</p>
            <p className="mt-2">
              {!live.known ? 'APEX has not reported whether live trading is armed.'
                : live.status.armed ? 'Live trading is armed.'
                  : 'Live trading is not armed, and this does not arm it.'}{' '}
              Every order is still previewed and confirmed.
            </p>
          </>
        )}
        mode="live"
        dangerous
        confirmLabel={`Use ${question?.name}`}
        onConfirm={() => {
          if (asking) setActive(asking);
          setAsking(null);
        }}
      />
    </section>
  );
};

/** Where orders go: the account in use, Zerodha's setup and daily login, and who cannot take orders. */
export const OrdersView: React.FC<Props> = ({ adapters, health }) => {
  const capabilities = useCapabilities();
  const live = capabilities.capabilities.filter((a) => takesOrders(a) && !a.execution?.simulated);
  const others = capabilities.capabilities.filter((a) => a.execution !== null && !takesOrders(a));

  return (
    <div className="flex flex-col gap-8">
      <AccountChoice adapters={adapters} />

      {live.map((adapter) => {
        const schema = adapters.schemas.find((s) => s.adapter_id === adapter.id);
        const config = adapters.configOf(adapter.id);
        const connection = adapters.connectionOf(adapter.id);
        const state = brokerState({ adapter, health, vault: adapters.vault, config, connection });
        const keys = ['api_key', 'api_secret'].every((key) => config.secrets_configured.includes(key));
        return (
          <section key={adapter.id} aria-labelledby={`broker-${adapter.id}-title`} className="flex flex-col gap-3">
            <div>
              <h2 id={`broker-${adapter.id}-title`} className="text-xl font-semibold">{adapter.display_name}</h2>
              <p className="text-sm" data-testid={`orders-${adapter.id}-state`}><StatusLabel tone={state.tone}>{state.word}</StatusLabel></p>
              {state.detail && <p className="break-words text-sm text-text-2">{state.detail}</p>}
            </div>
            {schema && (
              <AdapterRow schema={schema} config={config} vault={adapters.vault} onChanged={adapters.reload} summary={(
                <div>
                  <h3 className="text-sm font-semibold">API credentials</h3>
                  <p className="text-xs text-text-2">{hasSaved(config) ? 'Saved in the vault.' : 'None saved.'}</p>
                </div>
              )} />
            )}
            {/* The Kite login is the one sign-in the app can run itself. */}
            {adapter.id === 'zerodha' && <ZerodhaLogin ready={keys} vault={adapters.vault} connection={connection} onChanged={adapters.reload} />}
            <details className="max-w-reading" data-testid="session-tokens-details">
              <summary className="cursor-pointer text-sm text-text-2">Paste an access token instead (advanced)</summary>
              <div className="mt-2 flex flex-col items-start gap-2" data-testid="broker-settings-section">
                {connection?.configured
                  ? <div className="w-full"><SessionToken connection={connection} onChanged={adapters.reload} /></div>
                  : <p className="text-sm text-text-2">Save the API key first.</p>}
                <Button size="compact" variant="ghost" onClick={() => void adapters.reload()} data-testid="refresh-broker-connections">
                  <RefreshCw size={16} strokeWidth={1.5} aria-hidden="true" />
                  Refresh
                </Button>
              </div>
            </details>
          </section>
        );
      })}

      <section aria-labelledby="blocked-title">
        <h2 id="blocked-title" className="text-xl font-semibold">Cannot take orders</h2>
        <p className="text-sm text-text-2">Data plugins cannot take orders either.</p>
        <ul>
          {others.map((adapter) => (
            <li key={adapter.id} className="border-b border-border py-2" data-testid={`orders-blocked-${adapter.id}`}>
              <h3 className="text-sm font-medium">{adapter.display_name}</h3>
              <p className="break-words text-xs text-text-2">{adapter.live_order_entry.blocked_reason}</p>
            </li>
          ))}
        </ul>
      </section>
    </div>
  );
};
