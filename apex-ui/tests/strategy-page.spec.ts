import { expect, test, type Page } from '@playwright/test';
import { strategyFileName, strategyNameError } from '../src/lib/strategyNames';
import { buildThread, codeOf } from '../src/lib/strategyThread';
import type { StrategyEventDto, StrategyRecordDto, VersionDto } from '../src/lib/types';
import { session } from './runHelpers';
import { calls, connectZerodha, fault, faultAtStart, logCommands, mock, violations } from './tradeHelpers';

const MINE = 'strategies/my_strategy.py';

const version = (patch: Partial<VersionDto>): VersionDto => ({
  seq: 1, kind: 'strategy', object_id: MINE, version: 1, action: 'create', actor: 'user', ts: '2026-12-05T10:00:00.000Z',
  content_hash: 'h1', size: 1, retained: true, parent_version: null, restored_from: null, summary: '', prev_hash: '', hash: '',
  ...patch,
});

const event = (patch: Partial<StrategyEventDto> & { action: string }): StrategyEventDto => ({
  id: patch.action + String(Math.random()), ts: '2026-12-05T11:00:00.000Z', actor: 'user', ok: true, summary: '', details: null,
  strategy_id: MINE, version: null, hash: null, broker_id: null, mode: null,
  ...patch,
});

const record = (events: StrategyEventDto[], versions = [version({ version: 2, content_hash: 'h2' }), version({})]): StrategyRecordDto =>
  ({ path: MINE, versions, events, truncated: false });

test.describe('A new strategy name', () => {
  test('is a plain file name', () => {
    expect(strategyFileName(' mom_2-a ')).toBe('mom_2-a.py');
    expect(strategyFileName('Mom.py')).toBe('Mom.py');
    expect(strategyNameError('mom')).toBeNull();
    for (const bad of ['', '  ', '.py', '..', '../evil', 'sub/mom.py', 'sub\\mom', '/tmp/mom', '.hidden', '-flag', 'a.b.py', 'mom.txt', 'two words', 'a'.repeat(65)]) {
      expect(strategyNameError(bad), JSON.stringify(bad)).not.toBeNull();
    }
  });
});

test.describe('The thread from draft to live', () => {
  const thread = (r: StrategyRecordDto | null, sessions = [] as ReturnType<typeof session>[], dirty = false) =>
    Object.fromEntries(buildThread({ path: MINE, record: r, sessions, dirty }).map((s) => [s.id, s]));

  test('shows only what is recorded', () => {
    const stages = thread(record([]));
    expect(stages.draft).toMatchObject({ status: 'recorded' });
    expect(stages.draft.text).toContain('Version 2');
    expect(stages.backtested).toMatchObject({ status: 'none', text: 'No backtest recorded' });
    expect(stages.paper).toMatchObject({ status: 'none', text: 'No paper run recorded' });
    expect(stages.live).toMatchObject({ status: 'none', text: 'No live run recorded' });
    expect(thread(record([], [])).draft).toMatchObject({ status: 'none', text: 'No saved version is recorded' });
    expect(thread(record([]), [], true).draft.text).toContain('unsaved edits');
    expect(thread(null).backtested).toMatchObject({ status: 'unknown', text: 'History not read' });
  });

  test('says whether the current code is the code that ran', () => {
    const old = event({ action: 'strategy.backtest', version: 1, hash: 'h1' });
    expect(thread(record([old])).backtested.text).toBe('1 recorded, none on the saved code');
    const current = event({ action: 'strategy.backtest', version: 2, hash: 'h2' });
    expect(thread(record([current, old])).backtested.text).toBe('2 recorded, including the saved code');
    expect(thread(record([event({ action: 'strategy.backtest' })])).backtested.text).toBe('1 recorded, code version not recorded');
    expect(thread(record([event({ action: 'strategy.backtest', ok: false })])).backtested).toMatchObject({ status: 'none', text: 'No successful backtest recorded' });
    expect(codeOf(current, record([]).versions[0])).toBe('current');
    expect(codeOf(old, record([]).versions[0])).toBe('earlier');
  });

  test('a paper run and a live run are told apart, and a running session wins', () => {
    const paper = event({ action: 'strategy.start', mode: 'paper', broker_id: 'paper', hash: 'h2' });
    const failed = event({ action: 'strategy.start', mode: 'live', broker_id: 'zerodha', ok: false });
    const stages = thread(record([paper, failed]));
    expect(stages.paper).toMatchObject({ status: 'recorded', text: '1 recorded, including the saved code' });
    expect(stages.live).toMatchObject({ status: 'none', text: 'No live run recorded' });
    // The Copilot may start a session under the path without its folder.
    const running = thread(record([]), [session({ path: 'my_strategy.py', broker_id: 'zerodha' })]);
    expect(running.live).toMatchObject({ status: 'running', text: 'Running now on zerodha' });
    expect(running.paper.status).toBe('none');
    expect(thread(record([]), [session({ path: MINE, state: 'stopped' })]).paper.status).toBe('none');
  });
});

const editor = (page: Page) => page.getByTestId('strategy-editor');
const lines = (page: Page) => editor(page).locator('.view-lines');
const stage = (page: Page, id: string) => page.getByTestId(`stage-${id}`);

async function openStrategies(page: Page) {
  await page.goto('/');
  await page.getByTestId('tab-strategy').click();
  await expect(editor(page).locator('.monaco-editor')).toBeVisible({ timeout: 15000 });
  await expect(lines(page)).toContainText('Strategy');
}

async function type(page: Page, text: string) {
  await lines(page).click();
  await page.keyboard.press('ControlOrMeta+End');
  await page.keyboard.type(`\n# ${text}`);
  await expect(lines(page)).toContainText(text);
}

/** The editor draws only the lines on screen: bring the end into view before reading it. */
async function expectAtEnd(page: Page, text: string) {
  await expect(editor(page).locator('.monaco-editor')).toBeVisible({ timeout: 15000 });
  await lines(page).click();
  await page.keyboard.press('ControlOrMeta+End');
  await expect(lines(page)).toContainText(text);
}

async function save(page: Page) {
  await page.getByTestId('save-strategy').click();
  await expect(page.getByTestId('save-confirmation')).toBeVisible();
}

async function createFile(page: Page, name: string) {
  await page.getByTestId('strategy-new-file').click();
  await page.getByTestId('file-name-input').fill(name);
  await page.getByTestId('confirm-create-file').click();
}

async function renameTo(page: Page, name: string) {
  await page.getByTestId('strategy-rename').click();
  await page.getByTestId('strategy-rename-input').fill(name);
  await page.getByTestId('strategy-rename-confirm').click();
}

const api = (page: Page, name: string, ...args: unknown[]) => page.evaluate(
  async ([fn, values]) => {
    const tauri = await import('/src/lib/tauri.ts') as unknown as Record<string, (...a: unknown[]) => Promise<unknown>>;
    try {
      return { ok: await tauri[fn as string](...(values as unknown[])) };
    } catch (error) {
      return { error: (error as Error).message };
    }
  },
  [name, args] as const,
) as Promise<{ ok?: unknown; error?: string }>;

const versionRows = (page: Page) => page.getByTestId('strategy-version-row');

test.describe('One page per strategy', () => {
  test('shows the thread and the tabs Code, Backtests, Runs and Versions', async ({ page }) => {
    await openStrategies(page);
    await expect(page.getByTestId('strategy-title')).toHaveText('my_strategy.py');
    const tabs = page.getByTestId('strategy-ide').getByRole('tab');
    await expect(tabs).toHaveText(['Code', 'Backtests', 'Runs', 'Versions']);
    await expect(stage(page, 'draft')).toHaveAttribute('data-status', 'recorded');
    await expect(stage(page, 'draft')).toContainText('Version 1');
    await expect(stage(page, 'backtested')).toContainText('No backtest recorded');
    await expect(stage(page, 'paper')).toContainText('No paper run recorded');
    await expect(stage(page, 'live')).toContainText('No live run recorded');
    await expect(page.getByTestId('strategy-thread')).toContainText('records no promotion');
    await stage(page, 'backtested').click();
    await expect(page.getByTestId('strategy-backtest-setup')).toHaveAttribute('aria-selected', 'true');
  });

  test('has no separate Backtest section, and the backtest command opens the tab', async ({ page }) => {
    await openStrategies(page);
    await expect(page.getByTestId('tab-backtest')).toHaveCount(0);
    await page.getByTestId('tab-chart').click();
    const input = page.getByTestId('command-bar-input');
    await input.click();
    await input.fill(':BACKTEST');
    await input.press('Enter');
    await expect(page.getByTestId('backtest-panel')).toBeVisible();
    await expect(page.getByTestId('strategy-backtest-setup')).toHaveAttribute('aria-selected', 'true');
    await expect(page.getByTestId('tab-strategy')).toHaveAttribute('aria-current', 'page');
  });

  test('a backtest, a paper run and a live run are things the strategy has', async ({ page }) => {
    await openStrategies(page);
    await page.getByTestId('strategy-backtest-setup').click();
    await page.getByTestId('backtest-run').click();
    await expect(page.getByTestId('backtest-results')).toBeVisible();
    await expect(stage(page, 'backtested')).toContainText('1 recorded, including the saved code');
    const recorded = page.getByTestId('recorded-backtest');
    await expect(recorded).toHaveCount(1);
    await expect(recorded).toHaveAttribute('data-code', 'current');

    await page.getByTestId('strategy-tab-code').click();
    await page.getByTestId('execute-strategy').click();
    await expect(stage(page, 'paper')).toContainText('1 recorded');
    await expect(stage(page, 'live')).toContainText('No live run recorded');

    await mock(page, 'setMockSessions', [session({ path: MINE, broker_id: 'zerodha' })]);
    await expect(stage(page, 'live')).toHaveAttribute('data-status', 'running', { timeout: 8000 });
    await page.getByTestId('strategy-tab-runs').click();
    const running = page.getByTestId(`strategy-session-${MINE}`);
    await expect(running).toContainText('Live');
    await expect(running).toContainText('RELIANCE.NS');
    await expect(page.getByTestId('recorded-run').filter({ hasText: 'Started' })).toHaveAttribute('data-mode', 'paper');

    await mock(page, 'setMockSessions', []);
    await page.getByTestId('strategy-tab-code').click();
    await type(page, 'changed after the backtest');
    await save(page);
    await expect(stage(page, 'backtested')).toContainText('1 recorded, none on the saved code');
  });

  test('says so when the history cannot be read, and offers to try again', async ({ page }) => {
    await faultAtStart(page, 'strategy_record', { error: 'ledger closed' });
    await openStrategies(page);
    await expect(stage(page, 'backtested')).toContainText('History not read');
    await page.getByTestId('strategy-tab-versions').click();
    await expect(page.getByTestId('strategy-versions')).toContainText('ledger closed');
    await fault(page, 'strategy_record', null);
    await page.getByTestId('strategy-versions').getByRole('button', { name: 'Try again' }).click();
    await expect(versionRows(page)).toHaveCount(1);
  });
});

test.describe('A live run from the strategy page', () => {
  test('takes two separate clicks, and changing anything starts over', async ({ page }) => {
    await logCommands(page);
    await page.goto('/');
    await connectZerodha(page);
    await page.getByTestId('tab-strategy').click();
    await page.getByTestId('strategy-run-broker').selectOption('zerodha');
    const run = page.getByTestId('execute-strategy');
    await expect(run).toContainText('Run LIVE on');
    await run.dblclick();
    await expect(run).toContainText('Confirm: trade LIVE on');
    expect(await calls(page, 'run_strategy_file')).toEqual([]);
    await page.getByTestId('paper-strategy-quantity').fill('2');
    await expect(run).toContainText('Run LIVE on');
    expect(await calls(page, 'run_strategy_file')).toEqual([]);
    await run.click();
    await expect(run).toContainText('Confirm: trade LIVE on');
    await run.click();
    await expect.poll(async () => (await calls(page, 'run_strategy_file')).length).toBe(1);
    // The browser mock only: it records a live run, and no order is sent anywhere.
    await expect(stage(page, 'live')).toContainText('1 recorded');
    await expect(stage(page, 'paper')).toContainText('No paper run recorded');
  });
});

test.describe('Renaming a strategy', () => {
  test('keeps the history, and a version from the old name can be brought back', async ({ page }) => {
    await openStrategies(page);
    await page.getByTestId('strategy-backtest-setup').click();
    await page.getByTestId('backtest-run').click();
    await expect(page.getByTestId('recorded-backtest')).toHaveCount(1);
    await page.getByTestId('strategy-tab-code').click();
    await type(page, 'second version marker');
    await save(page);
    await createFile(page, 'other.py');
    await page.getByTestId('file-my_strategy.py').click();

    await page.getByTestId('strategy-rename').click();
    const input = page.getByTestId('strategy-rename-input');
    await input.fill('../escape');
    await expect(page.getByTestId('strategy-rename-error')).toContainText('letters');
    await expect(page.getByTestId('strategy-rename-confirm')).toBeDisabled();
    await input.fill('other');
    await page.getByTestId('strategy-rename-confirm').click();
    await expect(page.getByTestId('strategy-rename-error')).toContainText('already exists');
    await input.fill('trend');
    await input.press('Enter');
    await expect(page.getByTestId('strategy-rename-dialog')).toHaveCount(0);

    await expect(page.getByTestId('strategy-title')).toHaveText('trend.py');
    await expect(page.getByTestId('file-trend.py')).toHaveAttribute('aria-current', 'true');
    await expect(page.getByTestId('file-my_strategy.py')).toHaveCount(0);
    // The backtest recorded under the old name is still the strategy's.
    await expect(stage(page, 'backtested')).toContainText('1 recorded');

    await page.getByTestId('strategy-tab-versions').click();
    await expect(versionRows(page)).toHaveCount(3);
    await expect(versionRows(page).first()).toHaveAttribute('data-action', 'rename');
    await expect(versionRows(page).nth(1)).toHaveAttribute('data-name', MINE);
    const first = page.locator(`[data-testid="strategy-version-row"][data-name="${MINE}"][data-version="1"]`);
    await first.getByTestId('strategy-version-view').click();
    await expect(page.getByTestId('strategy-version-content')).toContainText('class MyStrategy');
    await expect(page.getByTestId('strategy-version-content')).not.toContainText('second version marker');
    await first.getByTestId('strategy-version-restore').click();
    await expect(page.getByTestId('strategy-restore-dialog')).toContainText('new version');
    await page.getByTestId('strategy-restore-confirm').click();
    await expect(versionRows(page)).toHaveCount(4);
    await expect(page.getByTestId('file-my_strategy.py')).toHaveCount(0);
    await page.getByTestId('strategy-tab-code').click();
    await expect(lines(page)).not.toContainText('second version marker');

    // The name left behind is not offered as a deleted strategy.
    await page.getByTestId('audit-show-deleted-strategy').click();
    await expect(page.getByTestId('audit-deleted-empty-strategy')).toBeVisible();
    const activity = await api(page, 'listActivity', { kind: 'strategy', targetId: 'strategies/trend.py' });
    expect(JSON.stringify(activity.ok)).toContain('strategy.rename');
  });

  test('keeps unsaved edits, still unsaved', async ({ page }) => {
    await openStrategies(page);
    await type(page, 'not yet saved');
    await renameTo(page, 'trend');
    await expect(page.getByTestId('strategy-title')).toHaveText('trend.py');
    await expectAtEnd(page, 'not yet saved');
    await expect(page.getByTestId('strategy-unsaved')).toBeVisible();
    const saved = await api(page, 'listStrategyFiles');
    expect(JSON.stringify(saved.ok)).not.toContain('not yet saved');
  });
});

test.describe('Deleting a strategy', () => {
  test('is refused while it runs, by the page and by the backend', async ({ page }) => {
    await logCommands(page);
    await openStrategies(page);
    await mock(page, 'setMockSessions', [session({ path: MINE, held: true })]);
    await expect(page.getByTestId(`strategy-session-${MINE}`)).toBeVisible({ timeout: 8000 });

    await page.getByTestId('strategy-delete').click();
    await expect(page.getByTestId('strategy-delete-dialog')).toContainText('has a running session');
    await expect(page.getByTestId('strategy-delete-dialog')).not.toContainText('left a position');
    await expect(page.getByTestId('strategy-delete-confirm')).toBeDisabled();
    await page.getByTestId('confirm-cancel').click();
    await page.getByTestId('strategy-rename').click();
    await page.getByTestId('strategy-rename-input').fill('calm');
    await expect(page.getByTestId('strategy-rename-dialog')).toContainText('has a running session');
    await expect(page.getByTestId('strategy-rename-confirm')).toBeDisabled();
    await page.keyboard.press('Escape');
    expect(await calls(page, 'delete_strategy_file')).toEqual([]);

    for (const path of [MINE, 'my_strategy.py']) {
      expect((await api(page, 'deleteStrategyFile', path)).error).toContain('running session');
    }
    expect((await api(page, 'renameStrategyFile', MINE, 'calm')).error).toContain('running session');
    await expect(page.getByTestId('file-my_strategy.py')).toBeVisible();
  });

  test('says why when the backend refuses it', async ({ page }) => {
    await openStrategies(page);
    await fault(page, 'delete_strategy_file', { error: 'strategies/my_strategy.py has a running session on paper. Stop it first.' });
    await page.getByTestId('strategy-delete').click();
    await page.getByTestId('strategy-delete-confirm').click();
    await expect(page.getByTestId('strategy-delete-dialog')).toContainText('has a running session on paper');
    await expect(page.getByTestId('file-my_strategy.py')).toBeVisible();
  });

  test('can be undone from the deleted list, unsaved edits included', async ({ page }) => {
    await openStrategies(page);
    await type(page, 'typed but never saved');
    await page.getByTestId('strategy-delete').click();
    const dialog = page.getByTestId('strategy-delete-dialog');
    await expect(dialog).toContainText('unsaved edits are saved as a version first');
    await expect(page.getByTestId('confirm-cancel')).toBeFocused();
    await expect(page.getByTestId('strategy-delete-confirm')).toHaveText('Save and delete');
    await page.getByTestId('strategy-delete-confirm').click();

    await expect(page.getByTestId('file-my_strategy.py')).toHaveCount(0);
    // The folder stays empty: no starter file comes back to take its place.
    await expect(page.getByTestId('strategy-empty')).toContainText('No strategies yet');
    await page.getByTestId('audit-show-deleted-strategy').click();
    await page.getByTestId(`audit-restore-deleted-strategy-${MINE}`).click();
    await expect(page.getByTestId('file-my_strategy.py')).toBeVisible();
    await expectAtEnd(page, 'typed but never saved');
    await expect(page.getByTestId('strategy-unsaved')).toHaveCount(0);
  });

  test('creating a file cannot leave the strategy folder', async ({ page }) => {
    await openStrategies(page);
    await createFile(page, '../escape.py');
    await expect(page.getByTestId('strategy-error-banner')).toContainText('traversal');
    await expect(page.getByTestId('file-escape.py')).toHaveCount(0);
  });
});

test.describe('Unsaved edits are never silently discarded', () => {
  test('across sections, page tabs, layout modes, presets and closed tiles', async ({ page }) => {
    await openStrategies(page);
    await type(page, 'precious edit');

    await page.getByTestId('tab-chart').click();
    await page.getByTestId('tab-ml').click();
    await page.getByTestId('tab-strategy').click();
    await expectAtEnd(page, 'precious edit');

    for (const tab of ['strategy-backtest-setup', 'strategy-tab-runs', 'strategy-tab-versions', 'strategy-tab-code']) {
      await page.getByTestId(tab).click();
    }
    await expectAtEnd(page, 'precious edit');

    // Focus to tiles: the editor is a different component now.
    await page.getByTestId('view-mode-toggle').click();
    await page.getByTestId('tab-strategy').click();
    await expectAtEnd(page, 'precious edit');
    // Another area swaps every tile out.
    await page.getByTestId('tab-chart').click();
    await expect(page.getByTestId('tile-strategy')).toHaveCount(0);
    await page.getByTestId('tab-strategy').click();
    await expectAtEnd(page, 'precious edit');
    await page.getByTestId('tiles-preset-trading').click();
    await expect(page.getByTestId('tile-strategy')).toHaveCount(0);
    await page.getByTestId('tab-strategy').click();
    await expectAtEnd(page, 'precious edit');
    await page.getByTestId('tile-close-strategy').click();
    await page.getByTestId('tab-strategy').click();
    await expectAtEnd(page, 'precious edit');
    await page.getByTestId('view-mode-toggle').click();
    await expectAtEnd(page, 'precious edit');

    await expect(page.getByTestId('strategy-unsaved')).toBeVisible();
    const saved = await api(page, 'listStrategyFiles');
    expect(JSON.stringify(saved.ok)).not.toContain('precious edit');
  });

  test('each strategy keeps its own, and the list says which have them', async ({ page }) => {
    await openStrategies(page);
    await createFile(page, 'second.py');
    await expect(page.getByTestId('file-second.py')).toHaveAttribute('aria-current', 'true');
    await type(page, 'edit of the second');
    await page.getByTestId('file-my_strategy.py').click();
    await type(page, 'edit of the first');
    await expect(page.getByTestId('file-second.py')).toContainText('Unsaved');
    await page.getByTestId('file-second.py').click();
    await expectAtEnd(page, 'edit of the second');
    await expect(lines(page)).not.toContainText('edit of the first');
  });

  test('running the saved file in a backtest leaves them alone', async ({ page }) => {
    await logCommands(page);
    await openStrategies(page);
    await type(page, 'draft idea');
    await page.getByTestId('strategy-backtest-setup').click();
    await expect(page.getByTestId('backtest-run')).toHaveText('Save and run backtest');
    await page.getByTestId('backtest-run-saved').click();
    await expect(page.getByTestId('backtest-results')).toBeVisible();
    await expect(page.getByTestId('backtest-stale')).toContainText('without your unsaved edits');
    expect(await calls(page, 'save_strategy_file')).toEqual([]);
    await page.getByTestId('strategy-tab-code').click();
    await expectAtEnd(page, 'draft idea');
    await expect(page.getByTestId('strategy-unsaved')).toBeVisible();
  });

  test('text typed while a save is on its way stays in the editor', async ({ page }) => {
    await openStrategies(page);
    await type(page, 'sent with the save');
    await fault(page, 'save_strategy_file', { delayMs: 800 });
    await page.getByTestId('save-strategy').click();
    await type(page, 'typed during the save');
    await expect(page.getByTestId('save-confirmation')).toBeVisible();
    await expectAtEnd(page, 'typed during the save');
    await expect(page.getByTestId('strategy-unsaved')).toBeVisible();
  });
});

test.describe('The backtest tile', () => {
  test('shows the same backtest beside the code', async ({ page }) => {
    await openStrategies(page);
    await page.getByTestId('view-mode-toggle').click();
    await page.getByTestId('tab-strategy').click();
    await page.getByTestId('tiles-add-menu').click();
    await page.getByTestId('tiles-add-backtest').click();
    const tile = page.getByTestId('tile-backtest');
    await expect(tile.getByTestId('backtest-strategy-select')).toHaveValue(MINE);
    await tile.getByTestId('backtest-run').click();
    await expect(tile.getByTestId('backtest-results')).toBeVisible();
    await page.getByTestId('tile-strategy').getByTestId('strategy-backtest-setup').click();
    await expect(page.getByTestId('tile-strategy').getByTestId('backtest-results')).toBeVisible();
  });
});

for (const scheme of ['light', 'dark'] as const) {
  test(`accessibility of the strategy page and its dialogs, ${scheme}`, async ({ page }) => {
    test.slow();
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
    await openStrategies(page);
    await type(page, 'edit');
    const found: Record<string, string[]> = {};
    const check = async (name: string) => {
      const list = await violations(page);
      if (list.length) found[name] = list;
    };
    await check('code');
    await page.getByTestId('strategy-backtest-setup').click();
    await page.getByTestId('backtest-run').click();
    await expect(page.getByTestId('backtest-results')).toBeVisible();
    await check('backtests');
    await mock(page, 'setMockSessions', [session({ path: MINE, broker_id: 'zerodha', held: true, last_error: 'quote stale' })]);
    await page.getByTestId('strategy-tab-runs').click();
    await expect(page.getByTestId(`strategy-session-${MINE}`)).toBeVisible({ timeout: 8000 });
    await check('runs');
    await page.getByTestId('strategy-delete').click();
    await check('delete refused');
    await page.getByTestId('confirm-cancel').click();
    await mock(page, 'setMockSessions', []);
    await page.getByTestId('strategy-tab-versions').click();
    await versionRows(page).first().getByTestId('strategy-version-view').click();
    await check('versions');
    await page.getByTestId('strategy-rename').click();
    await page.getByTestId('strategy-rename-input').fill('a b');
    await check('rename');
    await page.keyboard.press('Escape');
    await page.getByTestId('audit-show-deleted-strategy').click();
    await check('deleted list');
    expect(found).toEqual({});
  });
}
