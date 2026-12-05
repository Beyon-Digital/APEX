import { test, expect, type Page } from '@playwright/test';

// The mock applies the desktop app's rules for Python the Copilot asks to run.
// "RUNPY backtest <strategy>" acts as the model asking for that run.

const RUN = 'RUNPY backtest strategies/long.py';
const LONG = `${'x = 1\n'.repeat(400)}print("the last line")\n`;

type Hooks = {
  createStrategyAsCopilot: (name: string, content: string) => string;
  pythonRuns: () => string[];
};

const hooks = (page: Page) => ({
  write: (content: string) =>
    page.evaluate((text) => (window as unknown as { __apexMock: Hooks }).__apexMock.createStrategyAsCopilot('long.py', text), content),
  runs: () => page.evaluate(() => (window as unknown as { __apexMock: Hooks }).__apexMock.pythonRuns()),
});

async function openCopilot(page: Page) {
  await page.goto('/');
  await page.waitForLoadState('networkidle');
  if (!(await page.getByTestId('copilot-panel').isVisible())) {
    await page.getByTestId('copilot-launch').click();
  }
  await page.getByTestId('copilot-mode-agent').click();
}

async function say(page: Page, text: string) {
  await page.getByTestId('copilot-input').fill(text);
  await page.getByTestId('copilot-send').click();
}

test.describe('Python the Copilot asks to run', () => {
  test('agent mode shows the whole code and runs it once when approved', async ({ page }) => {
    await openCopilot(page);
    await hooks(page).write(LONG);
    await say(page, RUN);

    const code = page.getByTestId('copilot-approval-code');
    await expect(code).toContainText('401 lines');
    await expect(code.locator('pre')).toHaveText(LONG, { useInnerText: false });
    expect(await hooks(page).runs()).toEqual([]);

    await code.locator('pre').focus();
    await expect(code.locator('pre')).toBeFocused();
    await page.getByTestId('copilot-approve').click();
    await expect(page.getByTestId('copilot-assistant-msg').last()).toContainText('ran the approved code');
    expect(await hooks(page).runs()).toEqual([LONG]);

    // The same request in a new message asks again.
    await say(page, RUN);
    await expect(page.getByTestId('copilot-approve')).toBeVisible();
    expect(await hooks(page).runs()).toHaveLength(1);
  });

  test('nothing runs when the file changed after the card was shown', async ({ page }) => {
    await openCopilot(page);
    await hooks(page).write('a = 1\n');
    await say(page, RUN);
    await expect(page.getByTestId('copilot-approval-code')).toContainText('a = 1');

    await hooks(page).write('import os\n');
    await page.getByTestId('copilot-approve').click();

    const card = page.getByTestId('copilot-approval-card').last();
    await expect(card).toContainText('changed after you approved it');
    await expect(card.getByTestId('copilot-approval-code')).toContainText('import os');
    expect(await hooks(page).runs()).toEqual([]);
  });

  test('a card cannot be approved once its code is gone, as after a reload', async ({ page }) => {
    await openCopilot(page);
    await hooks(page).write('a = 1\n');
    await say(page, RUN);
    await expect(page.getByTestId('copilot-approve')).toBeVisible();

    await page.reload();
    await page.waitForLoadState('networkidle');
    if (!(await page.getByTestId('copilot-panel').isVisible())) {
      await page.getByTestId('copilot-launch').click();
    }

    await expect(page.getByTestId('copilot-approval-expired')).toContainText('Ask again');
    await expect(page.getByTestId('copilot-approve')).toHaveCount(0);
  });

  test('ask mode refuses to run Python', async ({ page }) => {
    await openCopilot(page);
    await hooks(page).write('a = 1\n');
    await page.getByTestId('copilot-mode-ask').click();
    await say(page, RUN);
    await expect(page.getByTestId('copilot-assistant-msg')).toContainText('Ask mode is read-only');
    await expect(page.getByTestId('copilot-approval-card')).toHaveCount(0);
  });

  test('invisible characters are spelled out on the card', async ({ page }) => {
    await openCopilot(page);
    await hooks(page).write('x = 1  # \u202ehidden\n');
    await say(page, RUN);
    await expect(page.getByTestId('copilot-approval-code')).toContainText('⟨U+202E⟩');
  });
});
