import { toast } from 'sonner';
import { useWorkspaceStore } from '../stores/workspaceStore';

/** Make a change that throws panels away, and offer to take it back. */
export function withLayoutUndo(message: string, change: () => void) {
  const { area, tiles, restoreTiles } = useWorkspaceStore.getState();
  change();
  toast(message, { duration: 8_000, action: { label: 'Undo', onClick: () => restoreTiles(area, tiles) } });
}
