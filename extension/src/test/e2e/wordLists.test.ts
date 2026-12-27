/**
 * A word list for one language, in the editor.
 *
 * The forms of `Zorbhaus/Haus` come from a Hunspell dictionary, and the config
 * names its folder by a relative path. That worked on the command line, which
 * runs in the workspace, and did nothing here, where the core runs wherever
 * VS Code was started: only a real editor window shows the difference.
 */
import * as assert from 'node:assert';
import { existsSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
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

    test('a model word that brings nothing is marked with the reason, and one that helps is not', async () => {
        await settlesTo(BASELINE);
        // In the dictionary of the fixture `steht` has no flags, and `foo` is not in it.
        await writeWatched(LIST, 'Zorbhaus/Haus\nZorbfoo/foo\nZorbung/steht\n*Blorp\n');
        const marks = await eventually('two marked lines', () => {
            const found = ourDiagnostics(fixture(LIST));
            return found.length === 2 ? found : undefined;
        }, BUDGET_MS);
        const [unknown, formless] = [...marks].sort((a, b) => a.range.start.line - b.range.start.line);
        assert.strictEqual(unknown!.range.start.line, 1);
        assert.ok(unknown!.message.includes('no entry of the "de" dictionary'), unknown!.message);
        assert.strictEqual(formless!.range.start.line, 2);
        assert.ok(formless!.message.includes('no other forms in the "de" dictionary'), formless!.message);
        await vscode.workspace.openTextDocument(fixture(LIST));
        for (const { range } of marks) {
            const titles = (await codeActions(fixture(LIST), range)).map(action => action.title);
            assert.ok(!titles.some(title => title.startsWith('Install')), JSON.stringify(titles));
        }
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

/**
 * The folder of the dictionary renamed while VS Code is open. The engine is off, as
 * it may be when only the inflections are wanted, so nothing else would say why the
 * forms are not accepted. Needs a machine without a German dictionary of its own,
 * which would be used instead.
 */
suite('word lists while the dictionary is gone or damaged', () => {
    const CONFIG = '.languagecheck.yaml';
    const PACKS = fixture('packs').fsPath;
    const AWAY = `${PACKS}-away`;
    const DIC = `${PACKS}/de_DE.dic`;
    const dic = readFileSync(DIC, 'utf8');
    let config: string;

    const marked = async (uri: vscode.Uri): Promise<string[]> => {
        const opened = await vscode.workspace.openTextDocument(uri);
        return ourDiagnostics(uri).map(d => `${opened.getText(d.range)}: ${d.message}`);
    };
    const isMarked = (what: string, uri: vscode.Uri, start: string) =>
        eventually(what, async () => (await marked(uri)).find(mark => mark.startsWith(start)), BUDGET_MS);
    const noMarks = (uri: vscode.Uri) =>
        eventually(`no marks in ${uri.fsPath}`, async () => (await marked(uri)).length === 0, BUDGET_MS);

    suiteSetup(async function () {
        this.timeout(BUDGET_MS + 30_000);
        config = Buffer.from(await vscode.workspace.fs.readFile(fixture(CONFIG))).toString('utf8');
        await writeWatched(CONFIG, 'engines:\n  spell_language: en-US\n  hunspell:\n    enabled: false\n    search_paths: [packs]\n');
        await openInEditor(fixture(CONFIG));
    });

    teardown(() => {
        if (existsSync(AWAY)) renameSync(AWAY, PACKS);
        writeFileSync(DIC, dic);
    });

    suiteTeardown(async () => {
        await writeWatched(CONFIG, config);
    });

    test('the config and every line that needs it say so, until it is back', async () => {
        await noMarks(fixture(LIST));
        await noMarks(fixture(CONFIG));

        renameSync(PACKS, AWAY);
        const line = await isMarked('the line of the word', fixture(LIST), 'Zorbhaus/Haus: ');
        assert.ok(line.includes(PACKS), line);
        assert.strictEqual((await marked(fixture(LIST))).length, 1);
        const path = await isMarked('the folder in the config', fixture(CONFIG), 'packs: ');
        assert.ok(path.includes('no folder'), path);

        const [mark] = ourDiagnostics(fixture(LIST));
        const titles = (await codeActions(fixture(LIST), mark!.range)).map(action => action.title);
        assert.ok(titles.includes('Install the de dictionary'), JSON.stringify(titles));

        renameSync(AWAY, PACKS);
        await noMarks(fixture(LIST));
        await noMarks(fixture(CONFIG));
    });

    test('a dictionary whose end is missing is said to be damaged, until it is whole', async () => {
        await noMarks(fixture(LIST));
        await noMarks(fixture(CONFIG));

        writeFileSync(DIC, dic.replace(/^\d+/, '900'));
        const line = await isMarked('the line of the word', fixture(LIST), 'Zorbhaus/Haus: ');
        assert.ok(line.includes('states 900 entries'), line);
        const path = await isMarked('the folder in the config', fixture(CONFIG), 'packs: ');
        assert.ok(path.includes('states 900 entries'), path);

        // Installing would put one elsewhere, and this one would still be used.
        const [mark] = ourDiagnostics(fixture(LIST));
        const titles = (await codeActions(fixture(LIST), mark!.range)).map(action => action.title);
        assert.ok(!titles.some(title => title.startsWith('Install')), JSON.stringify(titles));

        writeFileSync(DIC, dic);
        await noMarks(fixture(LIST));
        await noMarks(fixture(CONFIG));
    });
});
