import React from 'react';
import { Plus } from 'lucide-react';
import { cn } from '../../lib/cn';
import { touchedKey, useArtifactStore } from '../../stores/artifactStore';
import { isDirty, useStrategyStore } from '../../stores/strategyStore';
import { DeletedObjects } from '../audit/DeletedObjects';
import { Button } from '../ui/button';
import { Input } from '../ui/input';
import { NavItem } from '../ui/nav-item';

interface Props {
  running: (path: string) => boolean;
  /** The new file field: `null` while closed, otherwise what has been typed. */
  naming: string | null;
  onNaming: (value: string | null) => void;
}

/** Every strategy file, the way to make one, and the deleted ones. */
export const StrategyList: React.FC<Props> = ({ running, naming, onNaming }) => {
  const files = useStrategyStore((s) => s.files);
  const disk = useStrategyStore((s) => s.disk);
  const activePath = useStrategyStore((s) => s.activePath);
  const status = useStrategyStore((s) => s.status);
  const touched = useArtifactStore((s) => s.copilotTouched);

  const create = async () => {
    if (await useStrategyStore.getState().create(naming ?? '')) onNaming(null);
  };

  return (
    <aside className="flex w-40 min-h-0 shrink-0 flex-col border-r border-border xl:w-52" aria-label="Strategy files">
      <div className="flex shrink-0 items-center justify-between gap-1 py-2 pl-3 pr-1">
        <h2 className="min-w-0 truncate text-sm font-semibold text-text">Strategies</h2>
        <Button size="compact" variant="ghost" className="gap-1 px-2" onClick={() => onNaming(naming ?? '')} data-testid="strategy-new-file">
          <Plus size={16} strokeWidth={1.5} aria-hidden="true" />
          New
        </Button>
      </div>
      {naming !== null && (
        <form className="flex shrink-0 flex-col gap-2 border-b border-border px-2 pb-2" onSubmit={(event) => { event.preventDefault(); void create(); }}>
          <Input
            size="compact"
            aria-label="File name"
            placeholder="name.py"
            value={naming}
            onChange={(event) => onNaming(event.target.value)}
            onKeyDown={(event) => { if (event.key === 'Escape') onNaming(null); }}
            autoFocus
            data-testid="file-name-input"
          />
          <div className="flex gap-2">
            <Button type="submit" size="compact" data-testid="confirm-create-file">Create</Button>
            <Button size="compact" variant="ghost" onClick={() => onNaming(null)}>Cancel</Button>
          </div>
        </form>
      )}
      <div className="flex min-h-24 flex-1 flex-col gap-1 overflow-auto px-2 pb-2" data-testid="strategy-file-list">
        {status === 'loading' && files.length === 0 && (
          <div aria-label="Loading strategy files" className="flex flex-col gap-2 p-2">
            {[0, 1, 2].map((i) => <span key={i} className="block h-5 rounded bg-surface-2" />)}
          </div>
        )}
        {files.map((file) => {
          const selected = file.path === activePath;
          const dirty = isDirty({ disk }, file);
          const busy = running(file.path);
          return (
            <NavItem
              key={file.path}
              onClick={() => useStrategyStore.getState().select(file.path)}
              selected={selected}
              aria-current={selected ? 'true' : undefined}
              title={file.path}
              data-testid={`file-${file.name}`}
              className={cn('h-auto min-h-9 flex-col items-start justify-center gap-0 py-1 text-left', selected && 'font-medium')}
            >
              <span className="w-full truncate">{file.name}</span>
              {(dirty || busy || touched[touchedKey('strategy', file.path)] !== undefined) && (
                <span className="flex flex-wrap items-center gap-2 text-xs font-normal text-text-2">
                  {dirty && <span>Unsaved</span>}
                  {busy && <span>Running</span>}
                  {touched[touchedKey('strategy', file.path)] !== undefined && (
                    <span className="rounded border border-border-strong px-1" title="Created or changed by the Copilot" data-testid={`copilot-badge-${file.name}`}>Copilot</span>
                  )}
                </span>
              )}
            </NavItem>
          );
        })}
      </div>
      <div className="max-h-64 shrink-0 overflow-auto border-t border-border p-1">
        <DeletedObjects kind="strategy" onRestored={(record) => { void useStrategyStore.getState().sync().then(() => useStrategyStore.getState().select(record.object_id)); }} />
      </div>
    </aside>
  );
};
