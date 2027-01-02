/**
 * SpeedFix over more than one file: which ones it goes through, and which it is on.
 *
 * uiSpeedFixWorkspace includes docs/** only. docs/a.md, docs/b.md and
 * drafts/c.md have one misspelling each, and docs/clean.md has none.
 */
import { expect, test, type FrameLocator } from '@playwright/test';
import * as fs from 'node:fs';
import * as path from 'node:path';

import { launchVSCode, openSpeedFix, runCommand, typeAtEnd, waitForExtension, waitForSquiggles, type LaunchOptions, type VSCodeWindow } from './vscodeWindow';

let window: VSCodeWindow;

test.afterEach(async () => {
    await window?.app.close();
});

const word = (panel: FrameLocator) => panel.locator('.error-text');
const done = (panel: FrameLocator) => panel.locator('.all-done-text');
const progress = (panel: FrameLocator) => panel.locator('.progress-text');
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
    // VS Code may start with either of them in front.
    await tab('a.md').click();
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

test('in workspace scope a switch to a clean file stays on that file', async () => {
    const panel = await openBoth('docs/clean.md');
    // By key: the tooltip of the tab clicked last can lie over the button.
    await press('w');
    await expect(progress(panel)).toContainText('(2 files)');
    await tab('clean.md').click();
    await new Promise(resolve => setTimeout(resolve, 2_000));
    await expect(tab('clean.md')).toHaveClass(/active/);
});

test('a check that lands leaves the user on a clean file, and a key still acts on the finding shown', async () => {
    const panel = await openBoth('docs/clean.md');
    await press('w');
    await expect(progress(panel)).toContainText('(2 files)');
    await tab('clean.md').click();
    await typeAtEnd(window.page, ' More of it.');
    await settle();
    await expect(tab('clean.md')).toHaveClass(/active/);
    await expect(word(panel)).toHaveText('recieve');

    await panel.locator('.action', { hasText: 'Ignore' }).click();
    await expect(word(panel)).toHaveText('beleive');
    await expect(progress(panel)).toContainText('(1 file)');
});

test('a file the config leaves out is said not to be checked', async () => {
    window = await launchVSCode('uiSpeedFixWorkspace', 'drafts/c.md');
    await waitForExtension(window.page);
    const panel = await openSpeedFix(window.page);
    await expect(done(panel)).toHaveText('This file is not checked: "include" in the config leaves it out.', { timeout: 30_000 });
    // Checked from then on, once the config selects it.
    fs.writeFileSync(path.join(window.workspace, '.languagecheck.yaml'), 'engines:\n  harper: true\n');
    await expect(word(panel)).toHaveText('seperate', { timeout: 30_000 });
});

test('workspace scope goes through every file include selects, and no other (#136)', async () => {
    const panel = await open('docs/a.md');
    await press('w');
    await expect(progress(panel)).toContainText('(2 files)', { timeout: 30_000 });
    await expect(word(panel)).toHaveText('recieve');
    await press('i');
    await expect(word(panel)).toHaveText('beleive', { timeout: 30_000 });
    await expect(progress(panel)).toContainText('1 / 1 (1 file)');
    await press('i');
    await expect(done(panel)).toHaveText('All done! No more issues across the workspace.');
    await expect(tab('c.md')).toHaveCount(0);
});

test('workspace scope says what is not checked any more after a config change, and checks it', async () => {
    const panel = await open('docs/a.md');
    await press('w');
    await expect(progress(panel)).toContainText('(2 files)', { timeout: 30_000 });
    // What is not open loses its findings with the old config.
    fs.writeFileSync(path.join(window.workspace, '.languagecheck.yaml'), 'engines:\n  harper: true\ninclude: ["docs/a.md", "drafts/**"]\n');
    await expect(progress(panel)).toContainText('1 / 1 (1 file)', { timeout: 30_000 });
    await press('i');
    await expect(done(panel)).toHaveText('No more issues in the files checked so far. Not checked yet: 1', { timeout: 30_000 });
    await panel.getByRole('button', { name: 'Check the rest' }).click();
    await expect(word(panel)).toHaveText('seperate', { timeout: 30_000 });
    await expect(tab('b.md')).toHaveCount(0);
});
