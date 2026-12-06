import { vaultStatus } from '../../lib/tauri';
import { useVaultStore } from '../../stores/vaultStore';

/** Asks the app to show the vault dialog, with the vault as it is now. */
export const openVault = async () => {
  const { status } = await vaultStatus();
  useVaultStore.setState({ status, dismissed: false });
};
