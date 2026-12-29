/**
 * The unknown-words panel: which words it lists, how the filter and the ticks
 * go together, and where a click on a word leads. fixtures/uiWords has a word
 * in two files, one in only the Typst file, a slip, and one in a folder the
 * config excludes.
 */
import { expect, test, type FrameLocator } from '@playwright/test';

import * as fs from 'node:fs';
import * as path from 'node:path';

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
    // A dialog drawn by the window, which a test can answer.
    window = await launchVSCode('uiWords', 'doc.md', { settings: { 'window.dialogStyle': 'custom' } });
    await waitForSquiggles(window.page);
    await runCommand(window.page, 'Language Check: Review Unknown Words');
    const panel = webview(window.page);
    await expect(rows(panel)).toHaveCount(2, { timeout: 30_000 });
    return panel;
}

const addButton = (panel: FrameLocator) => panel.getByRole('button', { name: /^Add to dictionary/ });
const dictionaryPath = () => path.join(window.workspace, '.languagecheck', 'dictionary.txt');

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
    await expect(rows(panel)).toHaveCount(4);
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

test('Ctrl+A stays in the panel, where VS Code would answer it with a second one', async () => {
    const panel = await openWords();
    // Where VS Code listens for the keys it is to act on.
    const seen = await panel.locator('main').evaluateHandle(main => {
        const keys: string[] = [];
        main.ownerDocument.defaultView!.addEventListener('keydown', (event: { key: string }) => keys.push(event.key));
        return keys;
    });
    await filter(panel).click();
    await window.page.keyboard.press('Control+a');
    await tick(panel, 'blorpword').focus();
    await window.page.keyboard.press('Control+a');
    await expect(panel.locator('.groups li input:checked')).toHaveCount(2);
    expect((await seen.jsonValue()).filter(key => key === 'a')).toEqual([]);
});

test('Shift extends a range, over both groups, and separate ranges add up', async () => {
    const panel = await openWords();
    await checkWorkspace(panel);
    // Three real words, and the slip in the group below.
    const ticked = (words: string[]) => expect(rows(panel).filter({ has: panel.locator('input:checked') }).locator('.word')).toHaveText(words);
    const all = ['snorfle', 'blorpword', 'größenmaß', 'recieve'];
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
    for (let i = 0; i < 3; i++) await window.page.keyboard.press('Shift+ArrowDown');
    await ticked(all);
    await window.page.keyboard.press('Shift+ArrowUp');
    await ticked(['snorfle', 'blorpword', 'größenmaß']);
});

test('it adds every ticked word, the hidden ones too, and leaves the slip alone', async () => {
    const panel = await openWords();
    await checkWorkspace(panel);
    await expect(addButton(panel)).toHaveText('Add to dictionary: 0');
    await expect(addButton(panel)).toHaveAttribute('aria-disabled', 'true');

    await tick(panel, 'snorfle').check();
    await tick(panel, 'blorpword').check();
    await tick(panel, 'größenmaß').check();
    await filter(panel).click();
    await window.page.keyboard.type('snorfle ');
    await expect(rows(panel)).toHaveCount(1);
    await expect(addButton(panel)).toHaveText('Add to dictionary: 3');
    await expect(panel.getByText('Hidden by the filter: 2')).toBeVisible();

    await addButton(panel).click();
    await expect(rows(panel)).toHaveCount(0);
    await expect(addButton(panel)).toHaveText('Add to dictionary: 0');
    const words = fs.readFileSync(dictionaryPath(), 'utf8').split('\n').filter(line => line && !line.startsWith('#'));
    expect(new Set(words)).toEqual(new Set(['blorpword', 'größenmaß', 'snorfle']));

    // What was not ticked is still reported, after a new check of everything.
    await filter(panel).click();
    await window.page.keyboard.press('Control+a');
    await window.page.keyboard.press('Delete');
    // Its suggestions lie over the button below.
    await window.page.keyboard.press('Escape');
    await panel.getByRole('button', { name: 'Check whole workspace' }).click();
    await expect(panel.getByRole('button', { name: 'Checking workspace...' })).toHaveCount(0, { timeout: 60_000 });
    await expect(panel.locator('.word')).toHaveText(['recieve']);
    await expect(window.page.locator('.editor-group-container .squiggly-warning')).toHaveCount(1);
});

test('suggestions closed with Escape stay closed when the words change', async () => {
    const panel = await openWords();
    await filter(panel).click();
    await expect(panel.getByRole('option').first()).toBeVisible();
    await window.page.keyboard.press('Escape');
    await expect(panel.getByRole('option')).toHaveCount(0);

    // As a check that ends just then would send them.
    await panel.locator('body').evaluate(body => {
        const word = { key: 'zibble', word: 'zibble', count: 1, files: ['a.md'], languages: ['en'], suggestion: '', typo: false };
        body.ownerDocument.defaultView!.postMessage({ type: 'setWords', payload: { words: [word], checked: ['a.md'], scope: { include: [], exclude: [] } } }, '*');
    });
    await expect(panel.locator('.word')).toHaveText(['zibble']);
    await expect(panel.getByRole('option')).toHaveCount(0);

    // Typing opens them again.
    await window.page.keyboard.type('f');
    await expect(panel.getByRole('option').first()).toBeVisible();
});

/** Write `query` in the filter instead of what is there. */
async function filterBy(panel: FrameLocator, query: string): Promise<void> {
    await filter(panel).click();
    await window.page.keyboard.press('Control+a');
    await window.page.keyboard.type(`${query} `);
    // Its suggestions lie over the buttons below.
    await window.page.keyboard.press('Escape');
}

test('file: takes a pattern as include does, and a part of a path as text', async () => {
    const panel = await openWords();
    await checkWorkspace(panel);
    const all = await panel.locator('.word').allTextContents();
    for (const pattern of ['file:./chapters/**.typ', 'file:*/one.typ', 'file:"**/*.{typ,tex}"', 'file:CHAPTERS', 'file:./chapters']) {
        await filterBy(panel, pattern);
        await expect(row(panel, 'größenmaß'), pattern).toHaveCount(1);
        await expect(row(panel, 'recieve'), pattern).toHaveCount(0);
    }
    await filterBy(panel, 'file:*.typ');
    await expect(rows(panel)).toHaveCount(0);
    await filterBy(panel, '-file:*.typ');
    await expect(panel.locator('.word')).toHaveText(all);
    await filterBy(panel, 'file:cha**ers');
    await expect(panel.getByText('this file pattern cannot be read')).toBeVisible();
});

const fileLine = (panel: FrameLocator) => panel.locator('.file-line');
const checkFilesButton = (panel: FrameLocator) => panel.getByRole('button', { name: /^Check files/ });

test('a file filter says how many files are not checked yet, and checks those alone', async () => {
    const panel = await openWords();
    const write = (name: string, word: string) => fs.writeFileSync(path.join(window.workspace, name), `A ${word} stands here.\n`);
    // Nothing is said about files without a filter for them, and nothing moves when it is.
    await expect(fileLine(panel)).toHaveCount(0);
    const place = await panel.getByRole('button', { name: 'Check whole workspace' }).boundingBox();

    await filterBy(panel, 'files:chapters/**.typ');
    await expect(fileLine(panel)).toContainText('Files matching: 1, not checked yet: 1');
    expect(await panel.getByRole('button', { name: 'Check whole workspace' }).boundingBox()).toEqual(place);
    // Files that come later count too.
    write('chapters/two.typ', 'wuggleplonk');
    write('other.md', 'frobnitzel');
    await expect(fileLine(panel)).toContainText('Files matching: 2, not checked yet: 2');
    await expect(rows(panel)).toHaveCount(0);

    await checkFilesButton(panel).click();
    await expect(fileLine(panel)).toContainText('Files matching: 2, not checked yet: 0', { timeout: 60_000 });
    await expect(checkFilesButton(panel)).toHaveAttribute('aria-disabled', 'true');
    await expect(row(panel, 'größenmaß')).toHaveCount(1);
    await expect(row(panel, 'wuggleplonk')).toHaveCount(1);

    await filterBy(panel, 'file:other.md,doc.md');
    await expect(fileLine(panel)).toContainText('Files matching: 2, not checked yet: 1');
    await filterBy(panel, '');
    await expect(row(panel, 'frobnitzel')).toHaveCount(0);
});

test('a file filter without files to check says why', async () => {
    const panel = await openWords();
    const only = panel.getByRole('button', { name: 'Only check these files' });
    await filterBy(panel, 'file:nowhere/**.typ');
    await expect(fileLine(panel)).toHaveText('No file that can be checked matches this filter.');
    await expect(checkFilesButton(panel)).toHaveCount(0);
    await expect(only).toHaveAttribute('aria-disabled', 'true');
    await filterBy(panel, 'file:excluded/*');
    await expect(fileLine(panel).getByRole('status')).toHaveText('Files matching: 1, all left out by the config: exclude');
    await expect(only).toHaveAttribute('aria-disabled', 'true');
    // The search bar's own message takes the line.
    await filterBy(panel, 'file:chapters count:abc');
    await expect(panel.getByText('count:abc: not a number')).toBeVisible();
    await expect(fileLine(panel)).toBeHidden();
});

test('file: completes to files that were not checked', async () => {
    const panel = await openWords();
    await filter(panel).click();
    await window.page.keyboard.type('files:');
    await expect(panel.getByRole('option')).toContainText(['doc.md', 'chapters/one.typ']);
    await expect(panel.getByRole('option')).toHaveCount(2);
});

const dialog = (panel: FrameLocator) => panel.getByRole('dialog', { name: 'Choose files to check' });
const item = (panel: FrameLocator, name: string) => dialog(panel).getByRole('treeitem', { name, exact: true });
const option = (panel: FrameLocator, name: RegExp) => dialog(panel).getByRole('checkbox', { name });
const configText = () => fs.readFileSync(path.join(window.workspace, '.languagecheck.yaml'), 'utf8');

/** Put files with one unknown word each in the workspace, and open the dialog on every file there is. */
async function openChooser(panel: FrameLocator, files: Record<string, string>): Promise<void> {
    for (const [name, word] of Object.entries(files)) {
        const file = path.join(window.workspace, name);
        fs.mkdirSync(path.dirname(file), { recursive: true });
        fs.writeFileSync(file, `A ${word} stands here.\n`);
    }
    await filterBy(panel, 'file:**');
    const added = Object.keys(files).filter(name => !/^(?:excluded|node_modules)/.test(name)).length;
    await expect(fileLine(panel)).toContainText(`Files matching: ${added + 2}, `);
    await panel.getByRole('button', { name: 'Choose files...' }).click();
    await expect(dialog(panel)).toBeVisible();
}

test('files and folders are left out of one check, by mouse and by keyboard', async () => {
    const panel = await openWords();
    const before = configText();
    await openChooser(panel, { 'drafts/a.md': 'wuggleplonk', 'drafts/b.md': 'zibberflax', 'notes/c.md': 'frobnitzel', 'notes/d.md': 'glimmerock' });
    const check = dialog(panel).getByRole('button', { name: /^Check files/ });
    await expect(check).toHaveText('Check files: 6');

    await item(panel, 'drafts').click();
    await expect(item(panel, 'a.md')).toHaveAttribute('aria-checked', 'false');
    await expect(item(panel, 'All files')).toHaveAttribute('aria-checked', 'mixed');
    await expect(check).toHaveText('Check files: 4');

    // Down past the folder's name to its first file, and out again to the folder.
    await item(panel, 'notes').focus();
    await window.page.keyboard.press('ArrowRight');
    await window.page.keyboard.press('Space');
    await expect(item(panel, 'c.md')).toHaveAttribute('aria-checked', 'false');
    await window.page.keyboard.press('ArrowLeft');
    await expect(item(panel, 'notes')).toBeFocused();
    await window.page.keyboard.press('ArrowLeft');
    await expect(item(panel, 'd.md')).toHaveCount(0);
    await expect(check).toHaveText('Check files: 3');

    // Cancelled, it did nothing, and it starts afresh.
    await dialog(panel).getByRole('button', { name: 'Cancel' }).click();
    await expect(dialog(panel)).toHaveCount(0);
    await expect(fileLine(panel)).toContainText('Files matching: 6, not checked yet: 5');
    await panel.getByRole('button', { name: 'Choose files...' }).click();
    await expect(check).toHaveText('Check files: 6');

    // The filter of the dialog narrows what a folder ticks.
    await dialog(panel).getByRole('textbox', { name: 'Filter the files' }).fill('a.md');
    await item(panel, 'All files').click();
    await dialog(panel).getByRole('textbox', { name: 'Filter the files' }).fill('');
    await expect(item(panel, 'drafts')).toHaveAttribute('aria-checked', 'mixed');
    await expect(check).toHaveText('Check files: 5');
    await item(panel, 'notes').click();
    await check.click();
    await expect(dialog(panel)).toHaveCount(0);
    await expect(fileLine(panel)).toContainText('Files matching: 6, not checked yet: 3', { timeout: 60_000 });
    await expect(row(panel, 'zibberflax')).toHaveCount(1);
    for (const word of ['wuggleplonk', 'frobnitzel', 'glimmerock']) await expect(row(panel, word)).toHaveCount(0);
    expect(configText()).toBe(before);
});

test('what is left out can be added to exclude, a whole folder as one pattern', async () => {
    const panel = await openWords();
    const before = configText();
    await openChooser(panel, { 'drafts/a.md': 'wuggleplonk', 'drafts/b.md': 'zibberflax', 'notes/c.md': 'frobnitzel', 'notes/d.md': 'glimmerock' });
    const save = option(panel, /^Save to config/);
    // With nothing left out there is nothing to save.
    await expect(save).toBeDisabled();
    await item(panel, 'drafts').click();
    await item(panel, 'c.md').click();
    // Open and checked before, and left out from now on.
    await item(panel, 'doc.md').click();
    const place = await save.boundingBox();
    await save.check();
    await expect(dialog(panel).getByText('Added to exclude: doc.md, drafts, notes/c.md')).toBeVisible();
    expect(await save.boundingBox()).toEqual(place);

    // Set aside the config's exclude as well: the file it is about stays excluded later.
    await option(panel, /^Use the config's exclude/).uncheck();
    await expect(dialog(panel).getByText('so later checks leave them out again: 1')).toBeVisible();
    await dialog(panel).getByRole('button', { name: 'Check files: 3' }).click();
    await expect(row(panel, 'glimmerock')).toHaveCount(1, { timeout: 60_000 });
    await expect(row(panel, 'quibblesnatch')).toHaveCount(1, { timeout: 60_000 });
    expect(configText()).toBe(`${before}  - doc.md\n  - drafts\n  - notes/c.md\n`);
    await expect(checkFilesButton(panel)).toHaveAttribute('aria-disabled', 'true');
    await expect(panel.locator('.word').filter({ hasText: /recieve|wuggleplonk|zibberflax|frobnitzel/ })).toHaveCount(0);
});

test('what the config excludes is marked, and can be checked once, but not what is always left out', async () => {
    const panel = await openWords();
    const before = configText();
    await openChooser(panel, { 'node_modules/p/e.md': 'zibberflax' });
    await expect(item(panel, 'skip.md')).toHaveAttribute('aria-disabled', 'true');
    await expect(item(panel, 'skip.md')).toContainText('exclude: excluded/**');
    // Forced, since a test waits for a disabled row otherwise.
    await item(panel, 'skip.md').click({ force: true });
    await expect(item(panel, 'skip.md')).toHaveAttribute('aria-checked', 'false');
    await expect(dialog(panel).getByText('Always left out, such as those in node_modules: 1')).toBeVisible();
    await expect(dialog(panel).getByRole('button', { name: 'Check files: 2' })).toBeVisible();

    await option(panel, /^Use the config's exclude \(files: 1\)/).uncheck();
    await expect(item(panel, 'skip.md')).toHaveAttribute('aria-checked', 'true');
    await expect(item(panel, 'e.md')).toHaveCount(0);
    await expect(dialog(panel).locator('.warning')).toHaveCount(0);
    await dialog(panel).getByRole('button', { name: 'Check files: 3' }).click();
    await expect(row(panel, 'quibblesnatch')).toHaveCount(1, { timeout: 60_000 });
    await expect(row(panel, 'größenmaß')).toHaveCount(1);
    await expect(row(panel, 'zibberflax')).toHaveCount(0);
    // Its words stay when a click opens the file, which checks it again.
    await panel.getByRole('button', { name: 'quibblesnatch', exact: true }).click();
    await expect(window.page.locator('.tab', { hasText: 'skip.md' })).toBeVisible();
    await waitForSquiggles(window.page);
    await expect(row(panel, 'quibblesnatch')).toHaveCount(1);
    expect(configText()).toBe(before);
});

test('setting exclude aside warns when that makes many files', async () => {
    const panel = await openWords();
    await openChooser(panel, Object.fromEntries(Array.from({ length: 98 }, (_, i) => [`excluded/${i}.md`, 'zibberflax'])));
    const warning = dialog(panel).locator('.warning');
    await option(panel, /^Use the config's exclude/).uncheck();
    await expect(warning).toHaveText('This checks 101 files. The config excludes 99 of them.');
    await item(panel, 'doc.md').click();
    await expect(dialog(panel).getByRole('button', { name: 'Check files: 100' })).toBeVisible();
    await expect(warning).toHaveCount(0);
});

test('the files of the filter become the only ones checked', async () => {
    const panel = await openWords();
    await checkWorkspace(panel);
    const configPath = path.join(window.workspace, '.languagecheck.yaml');
    const before = fs.readFileSync(configPath, 'utf8');
    const only = panel.getByRole('button', { name: 'Only check these files' });
    await expect(panel.getByText('Not checked: excluded/**')).toBeVisible();
    // A filter that include cannot express is not offered.
    for (const query of ['', '-file:chapters', 'file:chapters OR count:1', 'count:1']) {
        await filterBy(panel, query);
        await expect(only, query).toHaveAttribute('aria-disabled', 'true');
    }

    await filterBy(panel, 'file:chapters');
    await only.click();
    await expect(panel.getByText('Only checked: chapters')).toBeVisible({ timeout: 30_000 });
    expect(fs.readFileSync(configPath, 'utf8')).toBe(`${before}\ninclude:\n  - chapters\n`);
    await expect(only).toHaveAttribute('aria-disabled', 'true');
    // Also without the filter: doc.md is open, and no longer checked.
    await filterBy(panel, '');
    await expect(row(panel, 'größenmaß')).toHaveCount(1, { timeout: 60_000 });
    await expect(row(panel, 'recieve')).toHaveCount(0);

    // What include lists by then is not replaced without asking.
    const button = (name: string) => window.page.locator('.monaco-dialog-box').getByRole('button', { name });
    await filterBy(panel, 'file:./*.md');
    await only.click();
    await expect(window.page.locator('.monaco-dialog-box')).toContainText('This replaces what "include" lists now: chapters');
    await button('Cancel').click();
    await expect(panel.getByText('Only checked: chapters')).toBeVisible();
    await only.click();
    await button('Replace').click();
    await expect(panel.getByText('Only checked: ./*.md')).toBeVisible({ timeout: 30_000 });
    await filterBy(panel, '');
    await expect(row(panel, 'recieve')).toHaveCount(1, { timeout: 60_000 });
    await expect(row(panel, 'größenmaß')).toHaveCount(0);

    await panel.getByRole('button', { name: 'Edit config' }).click();
    await expect(window.page.locator('.tab.active', { hasText: '.languagecheck.yaml' })).toBeVisible();
    await expect(only).toBeVisible();
});

test('a word that could not be added is named and stays ticked', async () => {
    const panel = await openWords();
    // A folder where the dictionary goes: no word can be written there.
    fs.mkdirSync(dictionaryPath(), { recursive: true });
    await tick(panel, 'blorpword').check();
    await addButton(panel).click();
    await expect(panel.getByRole('alert')).toContainText('Not added: blorpword (');
    await expect(tick(panel, 'blorpword')).toBeChecked();
    await expect(addButton(panel)).toHaveText('Add to dictionary: 1');
});
