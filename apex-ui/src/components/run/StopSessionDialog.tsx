import React from 'react';
import { formatQuantity } from '../../lib/format';
import { isActiveSession, type RunRow } from '../../lib/runs';
import { ConfirmDialog } from '../app/ConfirmDialog';

interface Props {
  row: RunRow;
  armed: boolean;
  halted: boolean;
  onClose: () => void;
  onConfirm: () => void;
}

/** What stopping a session does, said before it is done. Stopping is never blocked. */
export const StopSessionDialog: React.FC<Props> = ({ row, armed, halted, onClose, onConfirm }) => {
  const session = row.session!;
  const quantity = `${formatQuantity(session.quantity)} ${row.symbol}`;
  const refused = halted ? 'Trading is halted' : row.live && !armed ? 'Live trading is disarmed' : null;
  const over = !isActiveSession(session);
  return (
    <ConfirmDialog
      open
      onOpenChange={(open) => { if (!open) onClose(); }}
      title={`Stop ${row.name}?`}
      mode={row.live ? 'live' : 'paper'}
      description={
        <>
          <p className={row.live ? 'font-semibold text-danger' : 'text-text'}>{row.live ? `Live · ${row.brokerName}` : 'Paper, simulated'}</p>
          <p className="mt-2">Any order it is still waiting on is cancelled.</p>
          <p className="mt-2">
            {session.held
              ? `It holds a position it opened, so stopping sends a market order to close what it opened, up to ${quantity}.`
              : `If it has opened a position by the time it stops, it sends a market order to close it, up to ${quantity}.`}
          </p>
          {refused && (
            <p className="mt-2 text-danger">
              {session.held
                ? `${refused}, so that order will be refused and the position will stay open. Close it from Positions.`
                : `${refused}, so a closing order would be refused.`}
            </p>
          )}
          {over && <p role="alert" className="mt-2 text-danger">This session has already stopped.</p>}
        </>
      }
      confirmLabel={row.live ? 'Stop live session' : 'Stop session'}
      dangerous={row.live}
      confirmDisabled={over}
      onConfirm={onConfirm}
      testIds={{ content: 'run-stop-dialog' }}
    />
  );
};
