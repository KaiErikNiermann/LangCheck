/**
 * The unknown-words panel: which words it lists, how the filter and the ticks
 * go together, and where a click on a word leads. fixtures/uiWords has a word
 * in two files, one in only the Typst file, a slip, and one in a folder the
 * config excludes.
 */
import { expect, test, type FrameLocator } from '@playwright/test';

import { launchVSCode, runCommand, waitForSquiggles, webview, type VSCodeWindow } from './vscodeWindow';

let window: VSCodeWindow;

test.afterEach(async () => {
    await window?.app.close();
});

const rows = (panel: FrameLocator) => panel.locator('.groups li');
const row = (panel: FrameLocator, word: string) => rows(panel).filter({ has: panel.getByRole('button', { name: word, exact: true }) });
const tick = (panel: FrameLocator, word: string) => panel.getByRole('checkbox', { name: `Tick "${word}"` });
const filter = (panel: FrameLocator) => panel.getByRole('combobox', { name: 'Filter the words' });

async function openWords(): Promise<FrameLocator> {
    window = await launchVSCode('uiWords', 'doc.md');
    await waitForSquiggles(window.page);
    await runCommand(window.page, 'Language Check: Review Unknown Words');
    const panel = webview(window.page);
    await expect(rows(panel)).toHaveCount(2, { timeout: 30_000 });
    return panel;
}

/** Wait until the first editor has `text` for its cursor and selection. The status bar only tells it of the editor with focus. */
async function expectSelection(text: string): Promise<void> {
    await runCommand(window.page, 'View: Focus First Editor Group');
    await expect(window.page.locator('.statusbar-item', { hasText: /Ln \d+, Col \d+/ })).toContainText(text);
}

async function checkWorkspace(panel: FrameLocator): Promise<void> {
    await panel.getByRole('button', { name: 'Check whole workspace' }).click();
    await expect(row(panel, 'snorfle').locator('.count')).toHaveText('3', { timeout: 60_000 });
}

test('it lists the words of the open document, then of every file the config checks', async () => {
    const panel = await openWords();
    await expect(row(panel, 'blorpword').locator('.count')).toHaveText('1');
    await checkWorkspace(panel);
    await expect(row(panel, 'blorpword').locator('.count')).toHaveText('2');
    await expect(panel.getByRole('region', { name: 'Possible typos' }).locator('li')).toHaveText([/recieve/]);
    await expect(row(panel, 'quibblesnatch')).toHaveCount(0);
    await expect(rows(panel)).toHaveCount(3);
});

test('nothing is ticked at first, and a tick outlives a filter that hides it', async () => {
    const panel = await openWords();
    await checkWorkspace(panel);
    await expect(panel.locator('.groups li input:checked')).toHaveCount(0);

    await tick(panel, 'snorfle').check();
    await filter(panel).click();
    await window.page.keyboard.type('is:typo');
    await expect(rows(panel)).toHaveCount(1);
    await expect(row(panel, 'recieve')).toBeVisible();

    await window.page.keyboard.press('Control+a');
    await window.page.keyboard.type('count:>=2');
    await expect(rows(panel)).toHaveCount(2);
    await expect(tick(panel, 'snorfle')).toBeChecked();
    await expect(tick(panel, 'blorpword')).not.toBeChecked();
});

test('a filter it cannot read is said so', async () => {
    const panel = await openWords();
    await filter(panel).click();
    await window.page.keyboard.type('count:abc ');
    await expect(panel.getByText('count:abc: not a number')).toBeVisible();
});

test('a word goes to its uses in turn, in files that were not open', async () => {
    const panel = await openWords();
    await checkWorkspace(panel);
    const word = panel.getByRole('button', { name: 'snorfle', exact: true });
    // one.typ: twice in line 3, then in line 5, then the first again.
    // The cursor stands behind the word.
    const uses = ['Ln 3, Col 12', 'Ln 3, Col 45', 'Ln 5, Col 13', 'Ln 3, Col 12'];
    for (const use of uses) {
        await word.click();
        await expect(window.page.locator('.tab', { hasText: 'one.typ' })).toBeVisible();
        await expectSelection(`${use} (7 selected)`);
    }
});

test('the keyboard reaches everything: down from tick to tick, and Enter on a word', async () => {
    const panel = await openWords();
    await checkWorkspace(panel);
    await tick(panel, 'snorfle').focus();
    await window.page.keyboard.press('Space');
    await window.page.keyboard.press('ArrowDown');
    await expect(tick(panel, 'blorpword')).toBeFocused();
    await window.page.keyboard.press('Tab');
    await window.page.keyboard.press('Enter');
    // The panel keeps the keyboard, for the next word.
    await expect(panel.getByRole('button', { name: 'blorpword', exact: true })).toBeFocused();
    await expectSelection('(9 selected)');
});

test('Shift extends a range, over both groups, and separate ranges add up', async () => {
    const panel = await openWords();
    await checkWorkspace(panel);
    // Two real words, and the slip in the group below.
    const ticked = (words: string[]) => expect(rows(panel).filter({ has: panel.locator('input:checked') }).locator('.word')).toHaveText(words);
    const all = ['snorfle', 'blorpword', 'recieve'];
    await expect(panel.locator('.word')).toHaveText(all);

    await tick(panel, 'snorfle').click();
    await tick(panel, 'recieve').click({ modifiers: ['Shift'] });
    await ticked(all);
    // From the same start to a nearer end: the rest goes back.
    await tick(panel, 'blorpword').click({ modifiers: ['Shift'] });
    await ticked(['snorfle', 'blorpword']);

    // A range unticks when it starts with an untick; what is outside it stays.
    await tick(panel, 'blorpword').click();
    await tick(panel, 'recieve').click({ modifiers: ['Shift'] });
    await ticked(['snorfle']);
    // Another one beside the first.
    await tick(panel, 'recieve').click();
    await ticked(['snorfle', 'recieve']);

    await window.page.keyboard.press('Control+a');
    await ticked(all);
    await window.page.keyboard.press('Control+a');
    await ticked([]);

    await tick(panel, 'snorfle').focus();
    await window.page.keyboard.press('Shift+ArrowDown');
    await window.page.keyboard.press('Shift+ArrowDown');
    await ticked(all);
    await window.page.keyboard.press('Shift+ArrowUp');
    await ticked(['snorfle', 'blorpword']);
});
