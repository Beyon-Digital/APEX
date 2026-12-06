import React, { useCallback, useEffect, useState } from 'react';
import { CircleAlert } from 'lucide-react';
import { inspectPluginPackage, installPlugin } from '../../lib/tauri';
import type { PluginPreviewDto, PluginViewDto } from '../../lib/types';
import { Modal } from '../app/Modal';
import { Skeleton } from '../app/states';
import { Button } from '../ui/button';
import { Checkbox } from '../ui/checkbox';
import { FileButton } from '../ui/file-button';
import { Permissions } from './Permissions';
import { PACKAGE_TYPE, type Chosen } from './packageFile';

interface Props {
  file: Chosen;
  /** The installed copy of the same plugin, to keep what was already granted ticked. */
  installed: (id: string) => PluginViewDto | undefined;
  onChooseAnother: (file: File) => void;
  onClose: () => void;
  onInstalled: (plugin: PluginViewDto) => void;
}

const text = (err: unknown) => (err instanceof Error ? err.message : String(err));

const Notice: React.FC<{ children: React.ReactNode; bad?: boolean; testId?: string }> = ({ children, bad, testId }) => (
  <div role={bad ? 'alert' : 'note'} className="flex gap-2 text-sm text-text" data-testid={testId}>
    <CircleAlert size={16} strokeWidth={1.5} className={bad ? 'mt-0.5 shrink-0 text-danger' : 'mt-0.5 shrink-0 text-text-2'} aria-hidden="true" />
    <div className="min-w-0 break-words">{children}</div>
  </div>
);

const HEADLINE = { update: 'Updates', reinstall: 'Installs again', older: 'Replaces with an older version' } as const;

/**
 * What a chosen package is and everything it asks for, then the user's consent: trust in the
 * publisher's key, said explicitly, and what is granted. Nothing is installed until the end.
 */
export const InstallDialog: React.FC<Props> = ({ file, installed, onChooseAnother, onClose, onInstalled }) => {
  const [preview, setPreview] = useState<PluginPreviewDto | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [trust, setTrust] = useState(false);
  const [optional, setOptional] = useState<Record<string, boolean>>({});
  const [busy, setBusy] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);

  const inspect = useCallback(async () => {
    setPreview(null);
    setFailure(null);
    setRefusal(null);
    setTrust(false);
    if (file.error !== undefined) {
      setFailure(file.error);
      return;
    }
    try {
      const found = await inspectPluginPackage(file.base64);
      const before = installed(found.id);
      // Only what is already granted for exactly these places starts ticked.
      setOptional(Object.fromEntries(found.credentials.filter((c) => c.optional).map((c) => [
        c.name, Boolean(before && c.hosts.every((host) => before.grant.credentials[c.name]?.includes(host))),
      ])));
      setPreview(found);
    } catch (err) {
      setFailure(text(err));
    }
  }, [file, installed]);

  useEffect(() => { void inspect(); }, [inspect]);

  const needsTrust = preview !== null && preview.trust !== 'trusted';
  const ready = preview !== null && !preview.problem && (!needsTrust || trust) && !busy;

  const install = async () => {
    if (!preview || !ready || file.error !== undefined) return;
    setBusy(true);
    setRefusal(null);
    const granted = Object.entries(preview.requested.credentials)
      .filter(([name]) => !preview.credentials.find((c) => c.name === name)?.optional || optional[name]);
    try {
      const plugin = await installPlugin({
        package: file.base64,
        sha256: preview.sha256,
        publisher_key: preview.publisher_key,
        trust_publisher: trust,
        grant: { network: preview.requested.network, credentials: Object.fromEntries(granted) },
      });
      onInstalled(plugin);
    } catch (err) {
      setRefusal(text(err));
      setBusy(false);
    }
  };

  const verb = preview?.installed ? 'Update' : 'Install';

  return (
    <Modal title={preview ? `${verb} ${preview.name}` : 'Install a plugin'} onClose={() => { if (!busy) onClose(); }} keepOnOutsideClick testId="plugin-install">
      {!preview && !failure && <Skeleton label="Reading the package" lines={5} className="px-0" testId="plugin-install-reading" />}

      {failure && (
        <div className="flex flex-col gap-4">
          <Notice bad testId="plugin-install-failed">{failure}</Notice>
          <p className="break-all text-xs text-text-3">{file.name}</p>
          <div className="flex flex-wrap justify-end gap-2">
            <Button variant="ghost" onClick={onClose}>Close</Button>
            <FileButton accept={PACKAGE_TYPE} onFile={onChooseAnother} inputTestId="plugin-file-another">Choose another file</FileButton>
          </div>
        </div>
      )}

      {preview && (
        <div className="flex flex-col gap-4">
          {preview.problem && <Notice bad testId="plugin-install-problem">{preview.problem}</Notice>}
          {preview.description && <p className="break-words text-sm text-text-2">{preview.description}</p>}

          <dl className="flex flex-col gap-2 text-sm">
            <div><dt className="text-text-2">Publisher and version</dt><dd className="break-words text-text">{preview.publisher}, {preview.version}</dd></div>
            <div><dt className="text-text-2">Publisher key fingerprint</dt><dd className="break-words font-mono text-xs text-text" data-testid="plugin-fingerprint">{preview.fingerprint}</dd></div>
            <div><dt className="text-text-2">Package SHA-256</dt><dd className="break-all font-mono text-xs text-text" data-testid="plugin-hash">{preview.sha256}</dd></div>
          </dl>

          {preview.installed && (
            <div className="flex flex-col gap-1 text-sm" data-testid="plugin-update">
              <p className="font-medium text-text">{HEADLINE[preview.installed.change]}: version {preview.installed.version} is installed.</p>
              {preview.installed.asks_more.length === 0
                ? <p className="text-text-2">It asks for nothing beyond what you granted.</p>
                : (
                  <Notice testId="plugin-asks-more">
                    <p>It asks for more than you granted:</p>
                    <ul>{preview.installed.asks_more.map((more) => <li key={more} className="break-all">{more}</li>)}</ul>
                  </Notice>
                )}
            </div>
          )}
          {preview.trust === 'new_key' && (
            <Notice testId="plugin-new-key">Another key is already trusted for {preview.publisher}. Check that this one is theirs before trusting it.</Notice>
          )}

          <Permissions
            routes={preview.network}
            limits={preview.limits}
            timeframes={preview.timeframes}
            secrets={preview.credentials.map((c) => ({
              ...c,
              grant: c.optional ? (
                <label className="flex items-center gap-2">
                  <Checkbox checked={optional[c.name] ?? false} onChange={(e) => setOptional({ ...optional, [c.name]: e.target.checked })} data-testid={`plugin-grant-${c.name}`} />
                  Allow it to use this credential (optional)
                </label>
              ) : 'Required: installing allows it.',
            }))}
          />

          {!preview.problem && (
            <p className="text-sm text-text-2">Installing allows the network access and limits above. The plugin supplies prices only and cannot place orders.</p>
          )}
          {needsTrust && !preview.problem && (
            <label className="flex items-start gap-2 text-sm font-medium text-text">
              <Checkbox className="mt-0.5" checked={trust} onChange={(e) => setTrust(e.target.checked)} data-testid="plugin-trust" />
              <span className="min-w-0 break-words">I trust this key to sign plugins from {preview.publisher}</span>
            </label>
          )}
          {refusal && <Notice bad testId="plugin-install-refused">{refusal}</Notice>}
          <div className="flex flex-wrap justify-end gap-2">
            <Button variant="ghost" onClick={onClose} disabled={busy}>Cancel</Button>
            <Button variant="primary" onClick={() => void install()} disabled={!ready} data-testid="plugin-install-confirm">
              {busy ? 'Checking…' : verb}
            </Button>
          </div>
        </div>
      )}
    </Modal>
  );
};
