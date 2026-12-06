import React from 'react';
import { RefreshCw } from 'lucide-react';
import { usePolled } from '../../hooks/usePolled';
import { timeZoneLabel } from '../../lib/format';
import { isActiveSession } from '../../lib/runs';
import { getSystemHealth, listStrategySessionDetails } from '../../lib/tauri';
import type { AdapterHealthDto } from '../../lib/types';
import { useHealthStore } from '../../stores/healthStore';
import { useUiStore } from '../../stores/uiStore';
import { StatusLabel, type Tone } from '../app/StatusLabel';
import { EmptyState, ErrorNotice, Skeleton } from '../app/states';
import { Button } from '../ui/button';
import { Fact } from './Fact';
import { RiskSection } from './RiskSection';

const HEALTH_POLL_MS = 5000;

const TONES: Record<AdapterHealthDto['status'], Tone> = { healthy: 'ok', degraded: 'attention', unhealthy: 'bad' };
const ROLES: Record<string, string> = { market_data: 'Market data', execution: 'Execution' };

async function readHealth() {
  const health = await getSystemHealth();
  if (!Array.isArray(health?.adapters)) throw new Error('The app did not report system health.');
  return health;
}

async function readSessions() {
  const sessions = await listStrategySessionDetails();
  if (!Array.isArray(sessions)) throw new Error('The app did not list strategy sessions.');
  return sessions;
}

const formatUptime = (secs: number): string => `${Math.floor(secs / 3600)}h ${Math.floor((secs % 3600) / 60)}m ${secs % 60}s`;

const clock = (at: number) => `${new Date(at).toLocaleTimeString()} ${timeZoneLabel(new Date(at))}`;

const Adapters: React.FC<{ adapters: AdapterHealthDto[] }> = ({ adapters }) => (
  <div data-testid="health-adapters">
    {adapters.length === 0 ? (
      <EmptyState
        message="No adapter reports its health."
        actionLabel="Open connections"
        onAction={() => useUiStore.getState().openConnections('data')}
        testId="health-no-adapters"
        actionTestId="health-adapters-action"
        className="px-0"
      />
    ) : (
      <ul>
        {adapters.map((adapter) => (
          <li key={`${adapter.adapter_type}:${adapter.adapter_id}`} className="border-b border-border py-2 text-sm" data-testid={`adapter-${adapter.adapter_id}`} data-status={adapter.status}>
            <div className="flex flex-wrap items-baseline gap-x-2">
              <span className="min-w-0 break-all font-medium">{adapter.adapter_id}</span>
              <span className="mr-auto text-xs text-text-3">{ROLES[adapter.adapter_type] ?? adapter.adapter_type}</span>
              <StatusLabel tone={TONES[adapter.status] ?? 'attention'} className="inline-block first-letter:capitalize">{adapter.status}</StatusLabel>
            </div>
            {adapter.message && <p className="break-words text-xs text-text-2">{adapter.message}</p>}
          </li>
        ))}
      </ul>
    )}
  </div>
);

/** Whether trading is allowed, what limits it, and whether the app and its adapters are well. */
export const HealthMonitor: React.FC = React.memo(() => {
  const health = useHealthStore((s) => s.health);
  const read = usePolled(readHealth, HEALTH_POLL_MS, useHealthStore.getState().setHealth);
  const sessions = usePolled(readSessions, HEALTH_POLL_MS);
  const running = sessions.data && !sessions.error ? String(sessions.data.filter(isActiveSession).length) : sessions.error ? 'Not known' : 'Reading';

  return (
    <div className="flex h-full min-h-0 flex-col text-text" data-testid="health-monitor">
      <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-border px-3 py-2">
        <h2 className="mr-auto text-sm font-semibold">Health</h2>
        {read.readAt !== null && <span className="text-xs tabular-nums text-text-3">Read {clock(read.readAt)}</span>}
        <Button variant="ghost" size="icon" aria-label="Read health again" title="Read health again" onClick={() => void read.refresh()}>
          <RefreshCw size={16} strokeWidth={1.5} aria-hidden="true" />
        </Button>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto" role="region" aria-label="System health" tabIndex={0}>
        <div className="flex max-w-reading flex-col gap-8 p-4">
          <RiskSection />

          <section aria-labelledby="system-title">
            <h3 id="system-title" className="text-sm font-semibold">System</h3>
            {read.error && (
              <ErrorNotice onRetry={() => void read.refresh()} testId="health-error" retryTestId="health-retry" className="px-0">
                {health ? `These figures may be out of date: ${read.error}` : `Could not read system health: ${read.error}`}
              </ErrorNotice>
            )}
            {!health && !read.error && <Skeleton label="Reading system health" lines={5} testId="health-loading" className="px-0" />}
            {health && (
              <dl data-testid="health-overview">
                <Fact label="Uptime" testId="health-uptime">{formatUptime(health.uptime_secs)}</Fact>
                {/* The app sends 0 where it cannot measure: a running process never uses none. */}
                <Fact label="Memory" testId="health-memory" hint={health.memory_usage_mb > 0 ? undefined : 'APEX measures its own memory on Linux only.'}>
                  {health.memory_usage_mb > 0 ? `${health.memory_usage_mb} MB` : 'Not reported'}
                </Fact>
                <Fact label="Subscriptions" testId="health-subscriptions">{health.active_subscriptions}</Fact>
                <Fact label="Open orders" testId="health-open-orders">{health.open_orders}</Fact>
                {/* Health always sends 0 strategies, so they are counted from the sessions themselves. */}
                <Fact label="Strategy sessions running" testId="health-active-strategies" hint={sessions.error ? `Could not list sessions: ${sessions.error}` : undefined}>{running}</Fact>
              </dl>
            )}
          </section>

          <section aria-labelledby="adapters-title">
            <h3 id="adapters-title" className="text-sm font-semibold">Adapters</h3>
            {health ? <Adapters adapters={health.adapters} />
              : read.error ? <p className="mt-2 text-sm text-text-2">Adapter health is not known.</p>
                : <Skeleton label="Reading adapter health" lines={3} className="px-0" />}
          </section>
        </div>
      </div>
    </div>
  );
});

HealthMonitor.displayName = 'HealthMonitor';
