import React, { useState } from 'react';
import { strategyFileName, strategyNameError } from '../../lib/strategyNames';
import type { StrategyFileDto, StrategySessionInfoDto } from '../../lib/types';
import { useStrategyStore } from '../../stores/strategyStore';
import { ConfirmDialog } from '../app/ConfirmDialog';
import { Modal } from '../app/Modal';
import { Button } from '../ui/button';
import { Input } from '../ui/input';

const message = (err: unknown) => (err instanceof Error ? err.message : String(err));
const runningReason = (path: string, then: string) => `${path} has a running session. Stop it and wait for it to finish, then ${then} it.`;

export const RenameDialog: React.FC<{ file: StrategyFileDto; running: boolean; onClose: () => void }> = ({ file, running, onClose }) => {
  const current = file.name.replace(/\.py$/, '');
  const [name, setName] = useState(current);
  const [busy, setBusy] = useState(false);
  const [refused, setRefused] = useState<string | null>(null);
  const invalid = strategyNameError(name);
  const same = !invalid && strategyFileName(name) === file.name;
  const problem = invalid ?? refused;

  const rename = async (event: React.FormEvent) => {
    event.preventDefault();
    if (invalid || same || running || busy) return;
    setBusy(true);
    setRefused(null);
    try {
      await useStrategyStore.getState().rename(file.path, name);
      onClose();
    } catch (err) {
      setRefused(message(err));
      setBusy(false);
    }
  };

  return (
    <Modal title={`Rename ${file.name}`} onClose={onClose} testId="strategy-rename-dialog">
      <form onSubmit={(event) => void rename(event)} className="flex flex-col gap-2">
        <label className="flex flex-col gap-1 text-sm font-medium">
          New name
          <Input
            value={name}
            onChange={(e) => { setName(e.target.value); setRefused(null); }}
            aria-invalid={Boolean(problem)}
            aria-describedby="strategy-rename-help"
            autoComplete="off"
            spellCheck={false}
            data-autofocus
            data-testid="strategy-rename-input"
          />
        </label>
        <p id="strategy-rename-help" className="text-xs text-text-3">.py is added. Versions, backtests and runs move with the new name.</p>
        {problem && <p role="alert" className="break-words text-sm text-danger" data-testid="strategy-rename-error">{problem}</p>}
        {running && <p role="alert" className="break-words text-sm text-danger">{runningReason(file.path, 'rename')}</p>}
        <div className="mt-4 flex justify-end gap-2">
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" variant="primary" disabled={Boolean(invalid) || same || running || busy} data-testid="strategy-rename-confirm">Rename</Button>
        </div>
      </form>
    </Modal>
  );
};

interface DeleteProps {
  file: StrategyFileDto;
  dirty: boolean;
  running: boolean;
  /** The latest session, to say when it left a position behind. */
  last?: StrategySessionInfoDto;
  onClose: () => void;
}

export const DeleteDialog: React.FC<DeleteProps> = ({ file, dirty, running, last, onClose }) => {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const remove = async () => {
    setBusy(true);
    setError(null);
    try {
      await useStrategyStore.getState().remove(file.path);
      onClose();
    } catch (err) {
      setError(message(err));
      setBusy(false);
    }
  };

  return (
    <ConfirmDialog
      open
      onOpenChange={(open) => { if (!open) onClose(); }}
      title={`Delete ${file.name}?`}
      description={
        <>
          <p>The file leaves the strategies folder. Its history stays, and you can restore it from Show deleted.</p>
          {dirty && <p className="mt-2">Your unsaved edits are saved as a version first, so a restore brings them back.</p>}
          {!running && last?.held && <p className="mt-2 text-danger">Its last session left a position in {last.symbol} at {last.broker_id}. Deleting does not close it.</p>}
          {running && <p role="alert" className="mt-2 text-danger">{runningReason(file.path, 'delete')}</p>}
        </>
      }
      confirmLabel={dirty ? 'Save and delete' : 'Delete'}
      dangerous
      confirmDisabled={running}
      busy={busy}
      error={error}
      onConfirm={() => void remove()}
      testIds={{ content: 'strategy-delete-dialog', confirm: 'strategy-delete-confirm' }}
    />
  );
};
