import React from 'react';
import type { PluginLimitsDto } from '../../lib/types';
import { limitLines } from './words';

export interface Route {
  scheme: string;
  host: string;
  port: number;
  methods: string[];
  paths: string[];
}

export interface SecretUse {
  name: string;
  description: string;
  fields: string[];
  hosts: string[];
  /** Words or a control saying whether it is granted. */
  grant: React.ReactNode;
}

const heading = 'text-sm font-semibold text-text';
const code = 'break-all font-mono text-xs text-text';

/** Everything a plugin may do: where it may connect, which secret goes where, and its limits. */
export const Permissions: React.FC<{ routes: Route[]; secrets: SecretUse[]; limits: PluginLimitsDto; timeframes: string[] }> = ({ routes, secrets, limits, timeframes }) => (
  <div className="flex flex-col gap-4">
    <section className="flex flex-col gap-2" data-testid="plugin-network">
      <h5 className={heading}>Network access</h5>
      {routes.length === 0 && <p className="text-sm text-text-2">None. It cannot connect anywhere.</p>}
      <ul className="flex flex-col gap-2">
        {routes.map((route) => (
          <li key={`${route.scheme}://${route.host}:${route.port}`} className="text-sm text-text-2">
            <p>
              <span className="font-medium text-text">{route.methods.join(' and ')}</span> only, to <span className={code}>{route.scheme}://{route.host}:{route.port}</span>
            </p>
            <ul className="pl-3">
              {route.paths.map((path) => <li key={path} className={code}>{path}</li>)}
            </ul>
          </li>
        ))}
      </ul>
    </section>

    <section className="flex flex-col gap-2" data-testid="plugin-secrets">
      <h5 className={heading}>Credentials</h5>
      {secrets.length === 0 && <p className="text-sm text-text-2">None asked for.</p>}
      <ul className="flex flex-col gap-3">
        {secrets.map((secret) => (
          <li key={secret.name} className="flex flex-col gap-1 text-sm text-text-2" data-testid={`plugin-secret-${secret.name}`}>
            <p className="break-words"><span className="font-medium text-text">{secret.name}</span>{secret.description && `: ${secret.description}`}</p>
            <p className="break-words">Fields <span className={code}>{secret.fields.join(', ')}</span>. Sent only to <span className={code}>{secret.hosts.join(', ')}</span>. The plugin never sees the values.</p>
            <div className="text-text">{secret.grant}</div>
          </li>
        ))}
      </ul>
    </section>

    <section className="flex flex-col gap-2" data-testid="plugin-limits">
      <h5 className={heading}>Limits</h5>
      <dl className="flex flex-col gap-1 text-sm">
        {limitLines(limits).map(([name, value]) => (
          <div key={name} className="flex flex-wrap justify-between gap-x-3">
            <dt className="text-text-2">{name}</dt>
            <dd className="tabular-nums text-text">{value}</dd>
          </div>
        ))}
        <div className="flex flex-wrap justify-between gap-x-3">
          <dt className="text-text-2">History</dt>
          <dd className="text-text">{timeframes.length > 0 ? timeframes.join(', ') : 'None'}</dd>
        </div>
      </dl>
    </section>
  </div>
);
