import React from 'react';
import { CircleAlert } from 'lucide-react';
import { useArmStore } from '../../stores/armStore';
import { Button } from '../ui/button';

interface Props {
  message: string;
  /** Offer to arm live trading, which is what the message asks for. */
  arm?: boolean;
  armTestId?: string;
}

/** Why something cannot be sent right now, with the way out when there is one. */
export const LiveBlockNotice: React.FC<Props> = ({ message, arm, armTestId }) => {
  const askToArm = useArmStore((s) => s.ask);
  return (
    <div role="status" className="mt-3 flex items-start gap-2 text-sm text-text">
      <CircleAlert size={16} strokeWidth={1.5} className="mt-0.5 shrink-0 text-danger" aria-hidden="true" />
      <span className="min-w-0 flex-1 break-words">{message}</span>
      {arm && <Button size="compact" onClick={askToArm} data-testid={armTestId}>Arm</Button>}
    </div>
  );
};
