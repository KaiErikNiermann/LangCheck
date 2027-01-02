/**
 * SpeedFix over more than one file: which ones it goes through, and which it is on.
 *
 * uiSpeedFixWorkspace includes docs/** only. docs/a.md, docs/b.md and
 * drafts/c.md have one misspelling each, and docs/clean.md has none.
 */
import { expect, test, type FrameLocator } from '@playwright/test';
import * as fs from 'node:fs';
import * as path from 'node:path';

import { launchVSCode, openSpeedFix, runCommand, waitForSquiggles, type LaunchOptions, type VSCodeWindow } from './vscodeWindow';

let window: VSCodeWindow;

test.afterEach(async () => {
    await window?.app.close();
});

const word = (panel: FrameLocator) => panel.locator('.error-text');
const done = (panel: FrameLocator) => panel.locator('.all-done-text');
const press = (key: string) => window.page.keyboard.press(key);
const tab = (name: string) => window.page.locator('.tab', { hasText: name });

async function open(file: string, options?: LaunchOptions): Promise<FrameLocator> {
    window = await launchVSCode('uiSpeedFixWorkspace', file, options);
    await waitForSquiggles(window.page);
    return openSpeedFix(window.page);
}

/** Long enough for the checks under way to land: one landing late updates the panel whatever file it is on. */
const settle = () => new Promise(resolve => setTimeout(resolve, 4_000));

/** Both files open and checked, a.md in front, and SpeedFix over it. */
async function openBoth(other: string): Promise<FrameLocator> {
    window = await launchVSCode('uiSpeedFixWorkspace', 'docs/a.md', { alsoOpen: [other] });
    await waitForSquiggles(window.page);
    await tab(path.basename(other)).click();
    await settle();
    await tab('a.md').click();
    await settle();
    const panel = await openSpeedFix(window.page);
    await expect(word(panel)).toHaveText('recieve');
    await settle();
    return panel;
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

test('it follows a switch to another file', async () => {
    const panel = await openBoth('docs/b.md');
    await tab('b.md').click();
    await expect(word(panel)).toHaveText('beleive');
    await tab('a.md').click();
    await expect(word(panel)).toHaveText('recieve');
});

test('a file the config leaves out is said not to be checked', async () => {
    window = await launchVSCode('uiSpeedFixWorkspace', 'drafts/c.md');
    const panel = await openSpeedFix(window.page);
    await expect(done(panel)).toHaveText('This file is not checked: "include" in the config leaves it out.', { timeout: 30_000 });
    // Checked from then on, once the config selects it.
    fs.writeFileSync(path.join(window.workspace, '.languagecheck.yaml'), 'engines:\n  harper: true\n');
    await expect(word(panel)).toHaveText('seperate', { timeout: 30_000 });
});
