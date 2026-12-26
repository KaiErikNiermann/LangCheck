/**
 * A word list for one language, in the editor.
 *
 * The forms of `Zorbhaus/Haus` come from a Hunspell dictionary, and the config
 * names its folder by a relative path. That worked on the command line, which
 * runs in the workspace, and did nothing here, where the core runs wherever
 * VS Code was started: only a real editor window shows the difference.
 */
import * as assert from 'node:assert';
import * as vscode from 'vscode';

import { codeActions, eventually, fixture, openInEditor, ourDiagnostics, writeWatched } from './helpers';

const BUDGET_MS = 45_000;
const LIST = '.languagecheck/dictionary.de.txt';

/** A form the model does not have, a word the list rules out, and a slip. */
const BASELINE = ['Blorp', 'Zorbhasu', 'Zorbhauser'];

suite('word lists for one language', () => {
    let document: vscode.TextDocument;
    let list: string;

    const reported = (): string[] =>
        ourDiagnostics(document.uri).map(d => document.getText(d.range)).sort((a, b) => a.localeCompare(b, 'en'));

    async function settlesTo(expected: readonly string[]): Promise<void> {
        try {
            await eventually('the findings', () => JSON.stringify(reported()) === JSON.stringify(expected), BUDGET_MS);
        } catch {
            assert.deepStrictEqual(reported(), expected);
        }
    }

    suiteSetup(async function () {
        this.timeout(BUDGET_MS + 30_000);
        list = Buffer.from(await vscode.workspace.fs.readFile(fixture(LIST))).toString('utf8');
        document = await openInEditor(fixture('doc.md'));
    });

    teardown(async () => {
        await writeWatched(LIST, list);
        await settlesTo(BASELINE);
    });

    test('a word has the forms of its model, from a pack named by a relative path', async () => {
        await settlesTo(BASELINE);
    });

    test('a word added to the list is accepted at once, as written only', async () => {
        await settlesTo(BASELINE);
        await writeWatched(LIST, `${list}Zorbhauser\n`);
        await settlesTo(['Blorp', 'Zorbhasu']);
    });

    test('a word taken off the list is reported again, with all its forms', async () => {
        await settlesTo(BASELINE);
        await writeWatched(LIST, '*Blorp\n');
        await settlesTo(['Blorp', 'Zorbhasu', 'Zorbhaus', 'Zorbhauser', 'Zorbhäuser', 'Zorbhauses']);
    });

    test('a slip in a listed word is offered that word first', async () => {
        await settlesTo(BASELINE);
        const titles = await eventually('a fix for the slip', async () => {
            const finding = ourDiagnostics(document.uri).find(d => document.getText(d.range) === 'Zorbhasu');
            if (!finding) return undefined;
            const found = (await codeActions(document.uri, finding.range)).map(a => a.title);
            return found.includes('Ignore this issue') ? found : undefined;
        }, BUDGET_MS);
        assert.ok(titles[0]?.includes('Zorbhaus'), JSON.stringify(titles));
    });
});
