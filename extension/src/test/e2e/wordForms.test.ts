/**
 * The hints that show in a word list what a line brings.
 *
 * Only a real editor shows that the provider is asked for a plain text file and
 * that the core answers for it.
 */
import * as assert from 'node:assert';
import * as vscode from 'vscode';

import { eventually, fixture, inlayHints, openInEditor } from './helpers';

const BUDGET_MS = 45_000;
const GERMAN = '.languagecheck/dictionary.de.txt';
const ENGLISH = '.languagecheck/dictionary.en.txt';
const PLAIN = '.languagecheck/dictionary.txt';

async function setting(key: string, value: unknown): Promise<void> {
    await vscode.workspace.getConfiguration('languageCheck')
        .update(key, value, vscode.ConfigurationTarget.Global);
}

/** Each hint as `line: label`. */
async function shown(document: vscode.TextDocument): Promise<string[]> {
    return (await inlayHints(document)).map(hint => {
        const label = typeof hint.label === 'string' ? hint.label : hint.label.map(part => part.value).join('');
        return `${hint.position.line}: ${label}`;
    });
}

async function showsInTime(document: vscode.TextDocument, expected: readonly string[]): Promise<void> {
    try {
        await eventually('the hints', async () => JSON.stringify(await shown(document)) === JSON.stringify(expected), BUDGET_MS);
    } catch {
        assert.deepStrictEqual(await shown(document), expected);
    }
}

suite('word form hints', () => {
    let german: vscode.TextDocument;
    const THREE = ['1: ; Zorbhäusern, Zorbhäuser, Zorbhauses, …'];

    suiteSetup(async function () {
        this.timeout(BUDGET_MS);
        german = await openInEditor(fixture(GERMAN));
    });

    suiteTeardown(async () => {
        await setting('wordLists.showForms', undefined);
        await setting('wordLists.maxForms', undefined);
    });

    test('nothing is shown unless the setting is on', async () => {
        const inspected = vscode.workspace.getConfiguration('languageCheck').inspect('wordLists.showForms');
        assert.strictEqual(inspected?.defaultValue, false);
        await setting('wordLists.showForms', true);
        await showsInTime(german, THREE);
        // The core is up and has answered, so an empty answer now is the setting's.
        await setting('wordLists.showForms', false);
        await showsInTime(german, []);
    });

    test('a line shows no more forms than the bound, and says that there are more', async () => {
        await setting('wordLists.showForms', true);
        await setting('wordLists.maxForms', 2);
        await showsInTime(german, ['1: ; Zorbhäusern, Zorbhäuser, …']);
        // Past the schema's maximum, which a settings file typed by hand can be.
        await setting('wordLists.maxForms', 1000);
        await showsInTime(german, ['1: ; Zorbhäusern, Zorbhäuser, Zorbhauses, Zorbhauss']);
        await setting('wordLists.maxForms', undefined);
        await showsInTime(german, THREE);
    });

    test('an English list has the forms of its model words, a German one none for plain words', async () => {
        await setting('wordLists.showForms', true);
        await showsInTime(await openInEditor(fixture(ENGLISH)), ['0: ; blorpferring, blorpferred, blorpfers']);
        // The spelling language is German, so a plain word brings nothing.
        assert.deepStrictEqual(await shown(await openInEditor(fixture(PLAIN))), []);
    });

    test('the hints are no part of the file, and an unsaved line has none', async () => {
        await setting('wordLists.showForms', true);
        const document = await openInEditor(fixture(GERMAN));
        await showsInTime(document, THREE);
        const before = document.getText();
        assert.ok(!document.isDirty && !before.includes(';'), before);
        const edit = new vscode.WorkspaceEdit();
        edit.insert(document.uri, new vscode.Position(document.lineCount - 1, 0), 'Zorbdach/Haus\n');
        await vscode.workspace.applyEdit(edit);
        try {
            await showsInTime(document, THREE);
        } finally {
            await vscode.commands.executeCommand('workbench.action.files.revert');
        }
    });

    test('a document that is no word list has none', async () => {
        await setting('wordLists.showForms', true);
        assert.deepStrictEqual(await shown(await openInEditor(fixture('doc.md'))), []);
    });
});
