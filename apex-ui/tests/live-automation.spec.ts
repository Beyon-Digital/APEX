import { expect, test, type Page } from '@playwright/test';
import type { AutomationDto, VersionDto } from '../src/lib/types';
import { automation, automationRow, openRun } from './runHelpers';
import { arm, calls, connectZerodha, fault, logCommands, mock, open, violations } from './tradeHelpers';

/** The app's own backend calls, answered by the browser mock. */
const api = <T = unknown>(page: Page, fn: string, ...args: unknown[]) =>
  page.evaluate(async ([name, a]) => {
    const path = '/src/lib/tauri.ts';
    const mod = await import(/* @vite-ignore */ path) as Record<string, (...x: unknown[]) => Promise<unknown>>;
    return mod[name as string](...(a as unknown[]));
  }, [fn, args] as const) as Promise<T>;

const refusal = (page: Page, fn: string, ...args: unknown[]) =>
  api(page, fn, ...args).then(() => 'accepted', (err: Error) => err.message);

const rules = (page: Page) => api<AutomationDto[]>(page, 'listAutomations');
const rule = async (page: Page, id: string) => (await rules(page)).find((r) => r.id === id)!;

const request = (broker: string) => ({
  name: `On ${broker}`, kind: 'model_signal', symbol: 'INFY.NS', model_id: 'model_1', interval_secs: 60, quantity: 2, threshold: 0.6, broker_id: broker,
});

interface Preview { rule: AutomationDto; live: boolean; confirmation_id: string | null; expires_in_secs: number }
const preview = (page: Page, id: string) => api<Preview>(page, 'previewEnableAutomation', id);

const liveOff = (patch: Partial<AutomationDto> = {}) => automation({ id: 'a1', name: 'Live INFY', broker_id: 'zerodha', enabled: false, ...patch });

async function start(page: Page, automations: AutomationDto[] = []) {
  await logCommands(page);
  await open(page);
  await mock(page, 'setMockAutomations', automations);
}

test.describe('The browser mock holds the backend rules', () => {
  test('a new live rule is saved off, a paper rule on', async ({ page }) => {
    await start(page);
    expect((await api<AutomationDto>(page, 'createAutomation', request('zerodha'))).enabled).toBe(false);
    expect((await api<AutomationDto>(page, 'createAutomation', request('paper'))).enabled).toBe(true);
  });

  test('a live rule is switched on only with a single-use confirmation of exactly it', async ({ page }) => {
    await start(page, [liveOff(), liveOff({ id: 'a2' })]);
    expect(await refusal(page, 'setAutomationEnabled', 'a1', true)).toContain('not confirmed');
    expect(await refusal(page, 'setAutomationEnabled', 'a1', true, 'bogus')).toContain('not confirmed');
    const theirs = await preview(page, 'a2');
    expect(await refusal(page, 'setAutomationEnabled', 'a1', true, theirs.confirmation_id)).toContain('changed');
    const mine = await preview(page, 'a1');
    expect(mine).toMatchObject({ live: true, expires_in_secs: 60, rule: { id: 'a1', enabled: false } });
    expect(await api(page, 'setAutomationEnabled', 'a1', true, mine.confirmation_id)).toBe(true);
    expect((await rule(page, 'a1')).enabled).toBe(true);
    expect(await api(page, 'setAutomationEnabled', 'a1', false)).toBe(true);
    expect(await refusal(page, 'setAutomationEnabled', 'a1', true, mine.confirmation_id)).toContain('not confirmed');
    expect((await rule(page, 'a1')).enabled).toBe(false);
  });

  test('a confirmation expires, and one for a rule since changed is void', async ({ page }) => {
    await start(page, [liveOff()]);
    await mock(page, 'setMockConfirmationTtl', 0);
    const old = await preview(page, 'a1');
    expect(await refusal(page, 'setAutomationEnabled', 'a1', true, old.confirmation_id)).toContain('expired');
    await mock(page, 'setMockConfirmationTtl', 60);
    const shown = await preview(page, 'a1');
    await mock(page, 'setBrokerCanShort', 'zerodha', true);
    await api(page, 'setAutomationShort', 'a1', true);
    expect(await refusal(page, 'setAutomationEnabled', 'a1', true, shown.confirmation_id)).toContain('changed');
    expect((await rule(page, 'a1')).enabled).toBe(false);
  });

  test('paper needs no confirmation, and a broker that may not take live orders gets none', async ({ page }) => {
    await start(page, [automation({ id: 'p', enabled: false }), liveOff({ id: 'x', broker_id: 'angel_one' })]);
    expect(await preview(page, 'p')).toMatchObject({ live: false, confirmation_id: null });
    expect(await api(page, 'setAutomationEnabled', 'p', true)).toBe(true);
    expect(await refusal(page, 'previewEnableAutomation', 'x')).toContain('instruments are not mapped');
  });

  test('allowing shorts switches a live rule off; forbidding them leaves it on to cover', async ({ page }) => {
    await start(page, [liveOff({ enabled: true })]);
    await mock(page, 'setBrokerCanShort', 'zerodha', true);
    expect((await api<AutomationDto>(page, 'setAutomationShort', 'a1', true)).enabled).toBe(false);
    const shown = await preview(page, 'a1');
    await api(page, 'setAutomationEnabled', 'a1', true, shown.confirmation_id);
    expect((await api<AutomationDto>(page, 'setAutomationShort', 'a1', false)).enabled).toBe(true);
  });

  test('a restore never switches a live rule on', async ({ page }) => {
    await start(page);
    const created = await api<AutomationDto>(page, 'createAutomation', request('zerodha'));
    const shown = await preview(page, created.id);
    await api(page, 'setAutomationEnabled', created.id, true, shown.confirmation_id);
    await api(page, 'setAutomationEnabled', created.id, false);
    // Version 2 is the rule switched on.
    const record = await api<VersionDto>(page, 'ledgerRestore', 'automation', created.id, 2);
    expect((await rule(page, created.id)).enabled).toBe(false);
    expect(record.summary).toContain('never switches a live automation on');
    await api(page, 'deleteAutomation', created.id);
    await api(page, 'ledgerRestore', 'automation', created.id, 2);
    expect((await rule(page, created.id)).enabled).toBe(false);
  });
});

test.describe('Confirming in the dialog', () => {
  const dialog = (page: Page) => page.getByTestId('run-enable-dialog');
  const accept = (page: Page) => page.getByTestId('confirm-accept');

  async function ask(page: Page, patch: Partial<AutomationDto> = {}) {
    await logCommands(page);
    await open(page);
    await connectZerodha(page);
    await mock(page, 'setMockAutomations', [liveOff(patch)]);
    await openRun(page);
    await automationRow(page, 'a1').getByTestId('run-switch-on').click();
    await expect(dialog(page)).toBeVisible();
  }

  test('it asks the backend for what it shows and sends that confirmation', async ({ page }) => {
    await ask(page);
    await expect(accept(page)).toHaveText('Switch on live');
    await expect(dialog(page)).toContainText(/Confirmation expires in \d+s\./);
    await expect(page.getByTestId('confirm-cancel')).toBeFocused();
    expect((await calls(page, 'preview_enable_automation')).at(-1)).toEqual({ id: 'a1' });
    await accept(page).click();
    await expect(automationRow(page, 'a1').getByTestId('run-state')).toContainText('On', { timeout: 8000 });
    expect(await calls(page, 'set_automation_enabled')).toEqual([{ id: 'a1', enabled: true, confirmationId: expect.any(String) }]);
  });

  test('an expired confirmation is not sent; Review again asks for a new one', async ({ page }) => {
    await logCommands(page);
    await open(page);
    await connectZerodha(page);
    await mock(page, 'setMockConfirmationTtl', 1);
    await mock(page, 'setMockAutomations', [liveOff()]);
    await openRun(page);
    await automationRow(page, 'a1').getByTestId('run-switch-on').click();
    await expect(dialog(page)).toContainText('The confirmation expired. Review again.', { timeout: 8000 });
    await expect(accept(page)).toHaveText('Review again');
    expect(await calls(page, 'set_automation_enabled')).toEqual([]);
    await mock(page, 'setMockConfirmationTtl', 60);
    await accept(page).click();
    await expect(accept(page)).toHaveText('Switch on live');
    // A second Enter after reviewing never switches it on.
    await expect(page.getByTestId('confirm-cancel')).toBeFocused();
    await accept(page).click();
    await expect(dialog(page)).toHaveCount(0);
  });

  test('disarming while it is open voids the question', async ({ page }) => {
    await logCommands(page);
    await open(page);
    await connectZerodha(page);
    await arm(page);
    await mock(page, 'setMockAutomations', [liveOff()]);
    await openRun(page);
    await automationRow(page, 'a1').getByTestId('run-switch-on').click();
    await expect(accept(page)).toHaveText('Switch on live');
    await mock(page, 'disarm');
    await expect(dialog(page)).toContainText('Live trading was disarmed', { timeout: 10000 });
    await expect(accept(page)).toHaveText('Review again');
  });

  test('a refusal at sending is shown and the rule stays off', async ({ page }) => {
    await ask(page);
    await expect(accept(page)).toHaveText('Switch on live');
    // Spent elsewhere: the mock forgets every confirmation.
    await mock(page, 'forgetConfirmations');
    await accept(page).click();
    await expect(dialog(page)).toContainText('not confirmed');
    await expect(accept(page)).toHaveText('Review again');
    await page.getByTestId('confirm-cancel').click();
    await expect(automationRow(page, 'a1').getByTestId('run-state')).toHaveText('Off');
  });

  test('a preview the backend refuses says why and cannot be confirmed', async ({ page }) => {
    await logCommands(page);
    await open(page);
    await connectZerodha(page);
    await mock(page, 'setMockAutomations', [liveOff()]);
    await openRun(page);
    await fault(page, 'preview_enable_automation', { error: 'allow_live_trading is off' });
    await automationRow(page, 'a1').getByTestId('run-switch-on').click();
    await expect(dialog(page)).toContainText('allow_live_trading is off');
    await expect(accept(page)).toHaveText('Review again');
    await fault(page, 'preview_enable_automation', null);
    await accept(page).click();
    await expect(accept(page)).toHaveText('Switch on live');
    expect(await calls(page, 'set_automation_enabled')).toEqual([]);
  });

  for (const scheme of ['light', 'dark'] as const) {
    test(`the dialog and the saved-off notice pass the accessibility checks, ${scheme}`, async ({ page }) => {
      await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
      await ask(page);
      await expect(accept(page)).toHaveText('Switch on live');
      const found = await violations(page);
      await page.keyboard.press('Escape');
      await openAutomations(page);
      await createLive(page);
      await expect(page.getByTestId('automations-notice')).toBeVisible();
      found.push(...(await violations(page)).filter((v) => v.includes('automations-notice')));
      expect(found).toEqual([]);
    });
  }
});

async function openAutomations(page: Page) {
  await page.getByTestId('tab-automations').click();
  await expect(page.getByTestId('automations-panel')).toBeVisible();
}

/** The form offers a rule only once there is a model to run. */
async function createLive(page: Page) {
  await mock(page, 'trainModelCustom', { display_name: 'LF' });
  await page.getByTestId('automation-name').fill('Nightly');
  await page.getByTestId('automation-symbol').fill('INFY.NS');
  await page.getByTestId('automation-broker').fill('zerodha');
  await page.getByTestId('automation-create').click();
}

test.describe('Saying a live rule was saved switched off', () => {
  const notice = (page: Page) => page.getByTestId('automations-notice');

  test('on creating it in Automations; a paper rule says nothing', async ({ page }) => {
    await start(page);
    await openAutomations(page);
    await createLive(page);
    await expect(notice(page)).toContainText('Nightly is live, so it was saved switched off.');
    await expect(page.getByTestId('automation-toggle')).toHaveText('Resume');
    await notice(page).getByRole('button', { name: 'Dismiss' }).click();
    await page.getByTestId('automation-symbol').fill('TCS.NS');
    await page.getByTestId('automation-broker').fill('paper');
    await page.getByTestId('automation-create').click();
    await expect(page.getByTestId('automation-row')).toHaveCount(2);
    await expect(notice(page)).toHaveCount(0);
  });

  test('on creating it from a model', async ({ page }) => {
    await start(page);
    await mock(page, 'trainModelCustom', { display_name: 'LF' });
    await page.getByTestId('tab-ml').click();
    await page.getByTestId('ml-tab-models').click();
    await page.getByTestId('ml-model-row').first().click();
    await page.getByTestId('auto-symbol').fill('INFY.NS');
    await page.getByTestId('auto-broker').selectOption('zerodha');
    await page.getByTestId('auto-create').click();
    await expect(page.getByTestId('auto-created')).toContainText('It is live, so it was saved switched off.');
  });

  test('on allowing shorts for a live rule that is on', async ({ page }) => {
    await start(page, [liveOff({ enabled: true })]);
    await mock(page, 'setBrokerCanShort', 'zerodha', true);
    await openAutomations(page);
    await page.getByTestId('automation-short-toggle').click();
    await expect(notice(page)).toContainText('Live INFY was switched off');
    await expect(page.getByTestId('automation-toggle')).toHaveText('Resume');
  });

  test('on restoring it, from its history and from the deleted list', async ({ page }) => {
    await start(page);
    const created = await api<AutomationDto>(page, 'createAutomation', request('zerodha'));
    const shown = await preview(page, created.id);
    await api(page, 'setAutomationEnabled', created.id, true, shown.confirmation_id);
    await api(page, 'setAutomationEnabled', created.id, false);
    await openAutomations(page);
    await page.getByTestId(`audit-history-open-automation-${created.id}`).click();
    await page.getByTestId('audit-version-restore-2').click();
    await page.getByTestId('audit-history-confirm-yes').click();
    await expect(page.getByTestId('audit-history-message')).toContainText('On zerodha is live, so it was saved switched off.');
    await page.getByTestId('audit-history-close').click();
    await page.getByTestId('automation-delete').click();
    await page.getByTestId('audit-show-deleted-automation').click();
    await page.getByTestId(`audit-restore-deleted-automation-${created.id}`).click();
    await expect(page.getByTestId('audit-deleted-note-automation')).toContainText('On zerodha is live, so it was saved switched off.');
  });
});
