import React, { useCallback, useMemo, useState } from 'react';
import { cn } from '../../lib/cn';
import { formatTimestamp } from '../../lib/format';
import { exactTime } from '../ml/modelUtils';
import { listOrderEvents } from '../../lib/tauri';
import type { OrderEventDto } from '../../lib/types';
import { usePolled } from '../../hooks/usePolled';
import { useWorkspaceStore } from '../../stores/workspaceStore';
import { Modal } from '../app/Modal';
import { StatusLabel, type Tone } from '../app/StatusLabel';
import { EmptyState, ErrorNotice, Skeleton } from '../app/states';
import { useRovingList } from '../app/useRovingList';
import { Button } from '../ui/button';
import { Input } from '../ui/input';
import { Select } from '../ui/select';
import {
  STATE_LABEL, eventFacts, eventLabel, groupOrderEvents, shortHash, sourceLabel, sourceTarget,
  type OrderGroup, type OrderState,
} from './auditUtils';
import { VersionHistory } from './VersionHistory';

const POLL_MS = 3000;
const EVENT_LIMIT = 1000;

const STATE_TONES: Record<OrderState, Tone> = {
  submitted: 'off', unknown: 'attention', open: 'attention', partially_filled: 'attention', filled: 'ok', cancelled: 'off', rejected: 'bad', system: 'off',
};
const FILTER_STATES: OrderState[] = ['submitted', 'unknown', 'open', 'partially_filled', 'filled', 'cancelled', 'rejected'];
const badge = 'inline-block shrink-0 rounded border px-1 text-xs leading-4 first-letter:capitalize';

const sentence = (text: string) => (text === 'copilot' ? 'Copilot' : `${text.charAt(0).toUpperCase()}${text.slice(1).replace(/_/g, ' ')}`);

interface GroupProps {
  group: OrderGroup;
  active: boolean;
  itemProps: React.LiHTMLAttributes<HTMLLIElement> & { ref: (element: HTMLElement | null) => void };
  viewing: boolean;
  onView: (open: boolean) => void;
  inDrawer: boolean;
}

/** One order from request to final state: every event, who caused it and the hash that chains it. */
const Group: React.FC<GroupProps> = ({ group, active, itemProps, viewing, onView, inDrawer }) => {
  const target = sourceTarget(group.source);
  const system = group.state === 'system';
  return (
    <li
      {...itemProps}
      className={cn('border-b border-border py-3 focus-visible:-outline-offset-2', inDrawer ? 'px-1' : 'px-3')}
      data-testid="order-timeline-group" data-order-id={group.orderId} data-state={group.state} data-broker={group.brokerId}
    >
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-sm">
        {system ? (
          <h3 className="font-medium" data-testid="order-group-title">System events</h3>
        ) : (
          <>
            {group.symbol && <h3 className="font-medium">{group.side} {group.quantity ?? ''} {group.symbol}</h3>}
            <span className="min-w-0 break-all font-mono text-xs text-text-2" data-testid="order-group-id" title={group.orderId || 'This request never became a broker order'}>
              {group.orderId ? `order ${group.orderId.length > 14 ? `${group.orderId.slice(0, 14)}…` : group.orderId}` : 'not sent to a broker'}
            </span>
            <span className="text-xs text-text-3" data-testid="order-group-broker">{group.brokerId}</span>
            <span className="text-xs tabular-nums text-text-3">{formatTimestamp(group.events[0].ts)}</span>
            <StatusLabel tone={STATE_TONES[group.state]} className="inline-block text-xs first-letter:capitalize" testId="order-final-status">{STATE_LABEL[group.state]}</StatusLabel>
            <span className="flex-1" />
            <span className={cn(badge, group.source?.kind === 'kill_switch' ? 'border-danger text-text' : 'border-border-strong text-text-2')} data-testid="order-source-badge" title={group.source?.hash ? `content ${group.source.hash}` : undefined}>
              {group.source ? sourceLabel(group.source) : 'source not recorded'}
            </span>
            {target && (
              <>
                <Button size="compact" variant="ghost" tabIndex={active ? 0 : -1} className="h-6 px-2 text-xs text-accent hover:text-accent" onClick={() => onView(true)} title={`Open version ${target.version} of ${target.id} in the history viewer`} data-testid="order-source-link">
                  View {target.kind} v{target.version}
                </Button>
                <VersionHistory kind={target.kind} id={target.id} open={viewing} onClose={() => onView(false)} initialVersion={target.version} />
              </>
            )}
          </>
        )}
      </div>
      <ol className="mt-2 flex flex-col gap-2 border-l border-border pl-3">
        {group.events.map((e) => (
          <li key={e.seq} className="flex items-baseline gap-2 text-xs" data-testid="order-event" data-event={e.event} data-seq={e.seq}>
            <time className="w-16 shrink-0 tabular-nums text-text-3" dateTime={e.ts} title={exactTime(e.ts)}>{new Date(e.ts).toLocaleTimeString([], { hour12: false })}</time>
            <div className="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-2">
              <span className={cn('text-sm', /reject|failed/.test(e.event) && 'text-danger', e.event === 'outcome_unknown' && 'font-medium')} data-testid="order-event-name">{eventLabel(e.event)}</span>
              <span className="min-w-0 break-words text-text-2" data-testid="order-event-facts">{eventFacts(e)}</span>
              <span className="ml-auto font-mono text-text-3" title={`event hash ${e.hash}`}>{e.actor} {shortHash(e.hash)}</span>
            </div>
          </li>
        ))}
      </ol>
    </li>
  );
};

interface Props {
  /** Show only this order (no filters). Used by the blotter's Audit trail. */
  orderId?: string;
  brokerId?: string;
}

/** Order events grouped into one timeline per order: submitted, risk, ack, fills, final state, and what produced it. */
export const OrderTimeline: React.FC<Props> = ({ orderId, brokerId }) => {
  const single = Boolean(orderId);
  const read = useCallback(async (): Promise<OrderEventDto[]> => {
    const events = await listOrderEvents({ ...(orderId ? { orderId } : {}), ...(brokerId ? { brokerId } : {}), limit: EVENT_LIMIT });
    if (!Array.isArray(events)) throw new Error('The app did not list order events.');
    return events;
  }, [orderId, brokerId]);
  const { data, error, refresh } = usePolled(read, POLL_MS);
  const [broker, setBroker] = useState('');
  const [idQuery, setIdQuery] = useState('');
  const [sourceKind, setSourceKind] = useState('');
  const [state, setState] = useState<'' | OrderState>('');
  /** Which order's source version is open. */
  const [viewing, setViewing] = useState<string | null>(null);

  const groups = useMemo(() => groupOrderEvents(data ?? []), [data]);
  const brokers = useMemo(() => Array.from(new Set(groups.map((g) => g.brokerId).filter(Boolean))).sort(), [groups]);
  const sources = useMemo(() => Array.from(new Set(groups.map((g) => g.source?.kind).filter((k): k is string => Boolean(k)))).sort(), [groups]);
  const shown = useMemo(() => {
    const q = idQuery.trim().toLowerCase();
    return groups.filter((g) =>
      (!broker || g.brokerId === broker)
      && (!q || g.orderId.toLowerCase().includes(q))
      && (!sourceKind || g.source?.kind === sourceKind)
      && (!state || g.state === state));
  }, [groups, broker, idQuery, sourceKind, state]);
  const filtersActive = Boolean(broker || idQuery || sourceKind || state);
  const clear = () => { setBroker(''); setIdQuery(''); setSourceKind(''); setState(''); };
  const list = useRovingList(shown.map((g) => g.key));
  const select = 'flex-1 basis-32';

  return (
    <div className={cn('flex flex-col', !single && 'min-h-0 flex-1 overflow-y-auto')} data-testid={single ? 'order-timeline-single' : 'order-timeline'}>
      {!single && (
        <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-border px-3 py-2">
          <Input size="compact" className="basis-full" placeholder="Order id" aria-label="Filter by order id" value={idQuery} onChange={(e) => setIdQuery(e.target.value)} data-testid="orders-filter-id" />
          <Select size="compact" className={select} value={broker} onChange={(e) => setBroker(e.target.value)} aria-label="Filter by broker" data-testid="orders-filter-broker">
            <option value="">All brokers</option>
            {brokers.map((b) => <option key={b} value={b}>{b}</option>)}
          </Select>
          <Select size="compact" className={select} value={sourceKind} onChange={(e) => setSourceKind(e.target.value)} aria-label="Filter by source" data-testid="orders-filter-source">
            <option value="">All sources</option>
            {sources.map((s) => <option key={s} value={s}>{sentence(s)}</option>)}
          </Select>
          <Select size="compact" className={select} value={state} onChange={(e) => setState(e.target.value as '' | OrderState)} aria-label="Filter by status" data-testid="orders-filter-status">
            <option value="">Any status</option>
            {FILTER_STATES.map((s) => <option key={s} value={s}>{sentence(STATE_LABEL[s])}</option>)}
          </Select>
          {filtersActive && <Button size="compact" variant="ghost" onClick={clear} data-testid="orders-filter-clear">Clear</Button>}
          <span className="basis-full text-xs tabular-nums text-text-2" data-testid="orders-count">
            {data === null ? (error ? 'Not read' : 'Reading') : shown.length === groups.length ? `${groups.length} order${groups.length === 1 ? '' : 's'}` : `${shown.length} of ${groups.length} orders`}
          </span>
        </div>
      )}
      {error && (
        <ErrorNotice onRetry={() => void refresh()} testId="orders-error" retryTestId="orders-retry">
          {data ? `These timelines may be out of date: ${error}` : `Could not load order events: ${error}`}
        </ErrorNotice>
      )}
      <div className={cn(!single && 'min-h-48 flex-1 overflow-y-auto')}>
        {data === null && !error && <Skeleton label="Loading order events" lines={5} testId="orders-loading" />}
        {data !== null && !error && groups.length === 0 && (single
          ? <EmptyState message="No audit events were recorded for this order." actionLabel="Check again" onAction={() => void refresh()} testId="orders-empty" actionTestId="orders-empty-action" />
          : <EmptyState message="No orders recorded yet. Every state an order goes through is kept here as its own event." actionLabel="Open Trade" onAction={() => useWorkspaceStore.getState().setCommandTab('chart')} testId="orders-empty" actionTestId="orders-empty-action" />)}
        {groups.length > 0 && shown.length === 0 && (
          <EmptyState message="Nothing matches these filters." actionLabel="Clear filters" onAction={clear} testId="orders-no-match" actionTestId="orders-no-match-clear" />
        )}
        {shown.length > 0 && (
          <ul aria-label="Order timelines, newest first">
            {shown.map((g) => (
              <Group
                key={g.key}
                group={g}
                active={list.isActive(g.key)}
                itemProps={list.itemProps(g.key, sourceTarget(g.source) ? () => setViewing(g.key) : undefined)}
                viewing={viewing === g.key}
                onView={(open) => setViewing(open ? g.key : null)}
                inDrawer={single}
              />
            ))}
          </ul>
        )}
        {(data?.length ?? 0) >= EVENT_LIMIT && (
          <p className="px-3 py-2 text-xs text-text-3" data-testid="orders-truncated">Only the newest 1,000 events are read, so the oldest orders here may be missing their first events.</p>
        )}
      </div>
    </div>
  );
};

/** The audit trail of one order, beside the work (opened from the blotter). */
export const OrderAuditDrawer: React.FC<{ orderId: string; brokerId: string; onClose: () => void }> = ({ orderId, brokerId, onClose }) => (
  <Modal
    side
    title={<>Audit trail <span className="block break-all font-mono text-sm font-normal text-text-2">order {orderId}</span></>}
    onClose={onClose}
    testId="order-audit-drawer"
    closeLabel="Close audit trail"
    closeTestId="order-audit-close"
  >
    <OrderTimeline orderId={orderId} brokerId={brokerId} />
  </Modal>
);
