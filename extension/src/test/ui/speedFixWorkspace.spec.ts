/**
 * SpeedFix over more than one file: which ones it goes through, and which it is on.
 *
 * uiSpeedFixWorkspace includes docs/** only. docs/a.md, docs/b.md and
 * drafts/c.md have one misspelling each, and docs/clean.md has none.
 */
import { expect, test, type FrameLocator } from '@playwright/test';

import { launchVSCode, openSpeedFix, runCommand, waitForSquiggles, type LaunchOptions, type VSCodeWindow } from './vscodeWindow';

let window: VSCodeWindow;

test.afterEach(async () => {
    await window?.app.close();
});

const done = (panel: FrameLocator) => panel.locator('.all-done-text');
const press = (key: string) => window.page.keyboard.press(key);
const tab = (name: string) => window.page.locator('.tab', { hasText: name });

async function open(file: string, options?: LaunchOptions): Promise<FrameLocator> {
    window = await launchVSCode('uiSpeedFixWorkspace', file, options);
    await waitForSquiggles(window.page);
    return openSpeedFix(window.page);
}

test('an action leaves the panel in its editor group, and so does opening it again', async () => {
    const panel = await open('docs/a.md');
    await expect(tab('SpeedFix')).toHaveAttribute('aria-label', /Editor Group 2/);
    await press('i');
    await expect(done(panel)).toBeVisible();
    await expect(tab('SpeedFix')).toHaveAttribute('aria-label', /Editor Group 2/);
    await runCommand(window.page, 'Language Check: Open SpeedFix');
    await new Promise(resolve => setTimeout(resolve, 1_000));
    await expect(tab('SpeedFix')).toHaveAttribute('aria-label', /Editor Group 2/);
});
