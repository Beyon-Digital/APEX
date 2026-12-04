export type SettingsTab = 'accounts' | 'data' | 'ai' | 'trading' | 'general';

export const SETTINGS_TABS: { id: SettingsTab; label: string; hint: string }[] = [
  { id: 'accounts', label: 'Accounts', hint: 'Brokers, data keys, login' },
  { id: 'data', label: 'Market data', hint: 'Feeds and providers' },
  { id: 'ai', label: 'AI Copilot', hint: 'ChatGPT, API providers' },
  { id: 'trading', label: 'Trading', hint: 'Live safeguards, risk' },
  { id: 'general', label: 'General', hint: 'Look and storage' },
];
