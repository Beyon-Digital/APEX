import React, { useRef, useState } from 'react';
import { X } from 'lucide-react';
import { savePluginSettings } from '../../lib/tauri';
import type { PluginViewDto } from '../../lib/types';
import { Button } from '../ui/button';
import { Input } from '../ui/input';

interface Row { id: number; name: string; value: string }

/** How often the plugin is asked, and the settings handed to it as written. */
export const SettingsForm: React.FC<{ plugin: PluginViewDto; onChanged: () => Promise<void> }> = ({ plugin, onChanged }) => {
  const next = useRef(0);
  const row = (name: string, value: string): Row => ({ id: ++next.current, name, value });
  // Taken when the section is opened: a refresh of the list must not undo typing.
  const [seconds, setSeconds] = useState(String(plugin.poll_seconds));
  const [rows, setRows] = useState<Row[]>(() => Object.entries(plugin.settings).map(([name, value]) => row(name, value)));
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<{ ok: boolean; text: string } | null>(null);

  const change = (id: number, patch: Partial<Row>) => { setRows(rows.map((r) => (r.id === id ? { ...r, ...patch } : r))); setNotice(null); };

  const save = async (event: React.FormEvent) => {
    event.preventDefault();
    if (busy) return;
    const filled = rows.filter((r) => r.name.trim() || r.value.trim());
    const names = filled.map((r) => r.name.trim());
    if (new Set(names).size !== names.length) {
      setNotice({ ok: false, text: 'A setting is named twice.' });
      return;
    }
    setBusy(true);
    setNotice(null);
    try {
      await savePluginSettings(plugin.id, Number(seconds), Object.fromEntries(filled.map((r) => [r.name.trim(), r.value])));
      setRows(filled);
      setNotice({ ok: true, text: 'Saved. The plugin was started again.' });
      await onChanged();
    } catch (err) {
      setNotice({ ok: false, text: err instanceof Error ? err.message : String(err) });
    } finally {
      setBusy(false);
    }
  };

  return (
    <form onSubmit={(event) => void save(event)} className="flex flex-col gap-2" aria-label={`Settings of ${plugin.name}`} data-testid="plugin-settings">
      <label className="flex flex-col gap-1 text-sm font-medium text-text">
        Ask every (seconds)
        <Input size="compact" type="number" min={2} max={3600} step={1} value={seconds} onChange={(e) => { setSeconds(e.target.value); setNotice(null); }} className="w-32 tabular-nums" data-testid="plugin-poll-seconds" />
      </label>
      {rows.map((r, index) => (
        <div key={r.id} className="flex items-end gap-2">
          <label className="flex min-w-0 flex-1 flex-col gap-1 text-sm font-medium text-text">
            Setting {index + 1}
            <Input size="compact" value={r.name} onChange={(e) => change(r.id, { name: e.target.value })} data-testid={`plugin-setting-name-${index}`} />
          </label>
          <label className="flex min-w-0 flex-1 flex-col gap-1 text-sm font-medium text-text">
            Value {index + 1}
            <Input size="compact" value={r.value} onChange={(e) => change(r.id, { value: e.target.value })} data-testid={`plugin-setting-value-${index}`} />
          </label>
          <Button size="icon" variant="ghost" aria-label={`Remove setting ${index + 1}`} onClick={() => { setRows(rows.filter((other) => other.id !== r.id)); setNotice(null); }}>
            <X size={16} strokeWidth={1.5} aria-hidden="true" />
          </Button>
        </div>
      ))}
      <p className="text-xs text-text-3">Settings reach the plugin as written. Keys and secrets belong under credentials.</p>
      <div className="flex flex-wrap gap-2">
        <Button type="submit" size="compact" disabled={busy} data-testid="plugin-settings-save">Save plugin settings</Button>
        <Button size="compact" variant="ghost" onClick={() => setRows([...rows, row('', '')])} data-testid="plugin-setting-add">Add setting</Button>
      </div>
      {notice && <p role={notice.ok ? 'status' : 'alert'} className={notice.ok ? 'text-sm text-text-2' : 'break-words text-sm text-danger'}>{notice.text}</p>}
    </form>
  );
};
