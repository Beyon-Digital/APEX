import { listAutomations } from './tauri';
import type { AutomationDto } from './types';

/**
 * A live rule orders without asking once on, so it is switched on only with its owner's
 * confirmation. The same test as the backend's: anything but the paper broker.
 */
export const isLiveRule = (rule: Pick<AutomationDto, 'broker_id'>) => rule.broker_id !== 'paper';

export const savedOffMessage = (name: string) => `${name} is live, so it was saved switched off. It places no orders until you switch it on.`;

/** What to say after restoring a rule: `null` when the restore left nothing to point out. */
export async function restoredRuleNote(id: string): Promise<string | null> {
  try {
    const rule = (await listAutomations()).find((r) => r.id === id);
    return rule && isLiveRule(rule) && !rule.enabled ? savedOffMessage(rule.name) : null;
  } catch {
    return 'A restore never switches a live automation on. Check in Running whether it is on.';
  }
}
