import React, { useCallback, useEffect, useRef, useState } from 'react';
import { useMarketStore } from '../../stores/marketStore';
import { useUiStore } from '../../stores/uiStore';
import { useVaultStore } from '../../stores/vaultStore';
import { ErrorNotice, Skeleton } from '../app/states';
import { FileButton } from '../ui/file-button';
import { Button } from '../ui/button';
import { InstallDialog } from './InstallDialog';
import { openVault } from './openVault';
import { PACKAGE_TYPE, readPackage, type Chosen } from './packageFile';
import { PluginRow } from './PluginRow';
import { usePluginStore } from './pluginStore';

const REFRESH_MS = 3000;

/**
 * Data plugins, the part of the sources list that the user adds to: installing a signed package
 * with consent, and each installed one with its state, tickers, credentials, settings and
 * permissions. Mounted once, under Connections, Live data. `settled` says that what the host shows
 * above it has been read, so a link that asked for this section can be taken to it.
 */
export const PluginsSection: React.FC<{ settled: boolean }> = ({ settled }) => {
  const list = usePluginStore((s) => s.list);
  const error = usePluginStore((s) => s.error);
  const load = usePluginStore((s) => s.load);
  const changed = usePluginStore((s) => s.changed);
  const [chosen, setChosen] = useState<Chosen | null>(null);
  const [done, setDone] = useState<string | null>(null);

  // A plugin's state changes on its own: it starts, answers, fails. A source chosen on this screen
  // and the vault being locked or unlocked change what it says at once.
  const chosenSources = useMarketStore((s) => s.providerPrefs);
  const vault = useVaultStore((s) => s.status);
  useEffect(() => {
    void load();
    const id = setInterval(() => void load(), REFRESH_MS);
    return () => clearInterval(id);
  }, [load, chosenSources, vault]);

  // A link that asked for the plugins gets them, not the top of the page.
  const heading = useRef<HTMLHeadingElement>(null);
  const asked = useUiStore((s) => s.connectionsPart === 'plugins');
  const read = list !== null || error !== null;
  useEffect(() => {
    if (!asked || !read || !settled) return;
    heading.current?.focus({ preventScroll: true });
    heading.current?.scrollIntoView({ block: 'start' });
    useUiStore.getState().connectionsPartShown();
  }, [asked, read, settled]);

  const choose = useCallback((file: File) => {
    setDone(null);
    void readPackage(file).then(setChosen);
  }, []);
  const installed = useCallback((id: string) => usePluginStore.getState().list?.plugins.find((p) => p.id === id), []);

  const usable = list !== null && !list.problem;
  const empty = usable && list.plugins.length === 0;
  const wantsVault = usable && !list.vault_unlocked && list.plugins.some((p) => p.enabled && p.credentials.some((c) => c.granted));

  return (
    <section className="flex flex-col gap-3 pt-6" aria-labelledby="plugins-heading" data-testid="plugins-section">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0 flex-1 basis-64">
          <h3 id="plugins-heading" ref={heading} tabIndex={-1} className="scroll-mt-4 text-lg font-medium text-text">Data plugins</h3>
          <p className="max-w-reading text-sm text-text-2">Custom data sources are added as signed plugins. Each prices only the tickers you choose it for, and none can place orders.</p>
        </div>
        {usable && !empty && <FileButton accept={PACKAGE_TYPE} onFile={choose} inputTestId="plugin-file" data-testid="plugin-install-open">Install from file</FileButton>}
      </div>

      {done && <p role="status" className="break-words text-sm text-text-2" data-testid="plugin-done">{done}</p>}
      {!list && !error && <Skeleton label="Reading installed plugins" lines={3} className="px-0" testId="plugins-loading" />}
      {error && <ErrorNotice onRetry={() => void load()} testId="plugins-error" retryTestId="plugins-retry">Could not read the plugins: {error}</ErrorNotice>}
      {list?.problem && <ErrorNotice onRetry={() => void load()} testId="plugins-problem">{list.problem}</ErrorNotice>}

      {empty && (
        <div className="flex flex-col items-start gap-2">
          <p className="text-sm text-text-2" data-testid="plugins-empty">No plugins are installed.</p>
          <FileButton accept={PACKAGE_TYPE} onFile={choose} inputTestId="plugin-file" data-testid="plugin-install-open">Install from file</FileButton>
        </div>
      )}

      {wantsVault && (
        <div className="flex flex-wrap items-center gap-2 text-sm text-text" data-testid="plugins-vault">
          <p className="min-w-0 flex-1 basis-64">{list.vault_initialized ? 'The vault is locked, so plugins cannot use stored credentials.' : 'Plugin credentials are kept in the vault, which does not exist yet.'}</p>
          <Button size="compact" onClick={() => void openVault()}>{list.vault_initialized ? 'Unlock vault' : 'Create vault'}</Button>
        </div>
      )}

      {usable && !empty && (
        <ul className="divide-y divide-border border-y border-border">
          {list.plugins.map((plugin) => (
            <PluginRow key={plugin.id} plugin={plugin} unlocked={list.vault_unlocked} initialized={list.vault_initialized} onChanged={changed} />
          ))}
        </ul>
      )}

      {chosen && (
        <InstallDialog
          file={chosen}
          installed={installed}
          onChooseAnother={choose}
          onClose={() => setChosen(null)}
          onInstalled={(plugin) => {
            setChosen(null);
            setDone(`Installed ${plugin.name} ${plugin.version}. It prices no ticker until you choose it for one.`);
            void changed();
          }}
        />
      )}
    </section>
  );
};
