/**
 * German findings from LanguageTool are spelling findings like any other.
 *
 * LanguageTool names its German speller `GERMAN_SPELLER_RULE`, which reads
 * nothing like the English `MORFOLOGIK_RULE_EN_US`. The editor used to guess
 * from the name, so a German misspelling had no "Add to dictionary" and no
 * "Fix all".
 */
import * as assert from 'assert';
import * as vscode from 'vscode';

import { startFakeLanguageTool, type FakeLanguageTool } from '../fakeLanguageTool';
import { codeActions, eventually, fixture, openInEditor, ourDiagnostics } from './helpers';

const BUDGET_MS = 45_000;

/** Has an umlaut and a sharp s, so a byte offset taken for a character shows. */
const MISSPELLED = 'Größenwahnn';
const REPEATED = 'und und';

suite('German through LanguageTool', () => {
    const configUri = fixture('.languagecheck.yaml');
    let languageTool: FakeLanguageTool;
    let originalConfig: Uint8Array;
    let document: vscode.TextDocument;

    const reported = (): string[] => ourDiagnostics(document.uri).map(d => document.getText(d.range)).sort((a, b) => a.localeCompare(b));

    async function settlesTo(expected: readonly string[]): Promise<void> {
        await eventually(
            `the findings to be ${JSON.stringify(expected)}`,
            () => JSON.stringify(reported()) === JSON.stringify(expected),
            BUDGET_MS,
        );
    }

    /** The titles offered on the first finding that covers `text`. */
    async function titlesOn(text: string): Promise<string[]> {
        return eventually(`the quick fixes on ${text}`, async () => {
            const found = ourDiagnostics(document.uri).find(d => document.getText(d.range) === text);
            if (!found) return undefined;
            const titles = (await codeActions(document.uri, found.range)).map(a => a.title);
            // Offered on every finding, so its absence means the list was
            // asked for while a recheck was replacing it.
            return titles.includes('Ignore this issue') ? titles : undefined;
        }, BUDGET_MS);
    }

    suiteSetup(async function () {
        this.timeout(120_000);
        languageTool = await startFakeLanguageTool({
            languages: [['de', 'de-DE']],
            finds: [
                { text: MISSPELLED, ruleId: 'GERMAN_SPELLER_RULE', issueType: 'misspelling', replacements: ['Größenwahn'] },
                { text: REPEATED, ruleId: 'GERMAN_WORD_REPEAT_RULE', issueType: 'duplication', replacements: ['und'] },
            ],
        });
        originalConfig = await vscode.workspace.fs.readFile(configUri);
        await vscode.workspace.fs.writeFile(configUri, Buffer.from(
            `engines:\n  harper: false\n  spell_language: de-DE\n  languagetool:\n    enabled: true\n    url: "${languageTool.url}"\n`, 'utf8'));
        document = await openInEditor(fixture('doc.md'));
        await settlesTo([MISSPELLED, MISSPELLED, REPEATED]);
    });

    suiteTeardown(async () => {
        await vscode.workspace.fs.writeFile(configUri, originalConfig);
        // The core creates this when a word is added.
        await vscode.workspace.fs.delete(fixture('.languagecheck'), { recursive: true, useTrash: false })
            .then(undefined, () => undefined);
        await languageTool.close();
    });

    test('a grammar finding has no dictionary action', async () => {
        const titles = await titlesOn(REPEATED);
        assert.deepStrictEqual(titles.filter(t => t.includes('dictionary')), []);
    });

    test('a misspelling can be added to the dictionary or fixed everywhere', async () => {
        const titles = await titlesOn(MISSPELLED);
        assert.ok(titles.includes(`Add "${MISSPELLED}" to dictionary`), JSON.stringify(titles));
        assert.ok(titles.includes(`Fix all "${MISSPELLED}" in this file`), JSON.stringify(titles));
    });

    test('a word that was added is not reported again', async () => {
        await vscode.commands.executeCommand('language-check.addToDictionary', MISSPELLED);
        await settlesTo([REPEATED]);
        // The editor drops the findings itself; a fresh check asks the core.
        await vscode.commands.executeCommand('language-check.checkDocument');
        await settlesTo([REPEATED]);
    });
});
