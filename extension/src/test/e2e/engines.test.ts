/**
 * Checkers beside the built-in one, in the editor.
 *
 * On the command line everything runs in the workspace. Here the core runs
 * wherever VS Code was started, so a provider's script is only found when the
 * core is careful, and only a real editor window shows the difference.
 */
import * as assert from 'node:assert';
import * as vscode from 'vscode';

import { startFakeLanguageTool } from '../fakeLanguageTool';
import { codeActions, eventually, fixture, openInEditor, ourDiagnostics, writeWatched } from './helpers';

const BUDGET_MS = 45_000;
const CONFIG = '.languagecheck.yaml';
const SCRIPT = 'tools/check.sh';
const NO_BREAK_SPACE = '\u00a0';
const OPENING_QUOTE = '\u201c';
const CLOSING_QUOTE = '\u201d';

const read = async (file: string): Promise<string> =>
    Buffer.from(await vscode.workspace.fs.readFile(fixture(file))).toString('utf8');

suite('other checkers', () => {
    test('a provider script named by a relative path runs, and an edit to it shows', async () => {
        const script = await read(SCRIPT);
        const document = await openInEditor(fixture('doc.md'));
        const says = (message: string): Promise<true> => eventually(message, () =>
            ourDiagnostics(document.uri).map(d => d.message).join(', ') === message || undefined, BUDGET_MS);
        await says('house rule one');
        try {
            await writeWatched(SCRIPT, script.replace('rule one', 'rule two'));
            await vscode.commands.executeCommand('language-check.checkDocument');
            await says('house rule two');
        } finally {
            await writeWatched(SCRIPT, script);
        }
    });

    test('LanguageTool reads two words where only markup parts them, and one where it does not', async () => {
        const config = await read(CONFIG);
        const languageTool = await startFakeLanguageTool();
        try {
            await writeWatched(
                CONFIG,
                `engines:\n  harper: false\n  languagetool:\n    enabled: true\n    url: "${languageTool.url}"\n`,
            );
            // The tie of Typst is read as the space it is.
            for (const [file, space] of [['breaks.html', ' '], ['breaks.typ', NO_BREAK_SPACE]] as const) {
                const before = languageTool.read.length;
                await openInEditor(fixture(file));
                const text = await eventually(`LanguageTool to be sent ${file}`, () =>
                    languageTool.read.slice(before).find(sent => sent.includes('late')), BUDGET_MS);
                assert.strictEqual(text.trim(), `We sent the letter${space}today and unbelievably late.`, file);
            }
        } finally {
            await writeWatched(CONFIG, config);
            await languageTool.close();
        }
    });

    test('Typst sets straight quotes itself and writes a no-break space as a tilde', async () => {
        const config = await read(CONFIG);
        const languageTool = await startFakeLanguageTool({
            finds: [
                { text: 'z.B.', ruleId: 'ABKUERZUNG_LEERZEICHEN', issueType: 'typographical', replacements: [`z.${NO_BREAK_SPACE}B.`] },
                { text: '"Kiwi"', ruleId: 'EN_QUOTES', issueType: 'typographical', replacements: [`${OPENING_QUOTE}Kiwi${CLOSING_QUOTE}`] },
            ],
        });
        const underlined = async (file: string, count: number): Promise<vscode.Diagnostic[]> => {
            const document = await openInEditor(fixture(file));
            return eventually(`${count} findings in ${file}`, () => {
                const found = ourDiagnostics(document.uri);
                const fromLanguageTool = found.length === count
                    && found.every(d => d.message.includes(' on '));
                return fromLanguageTool ? found : undefined;
            }, BUDGET_MS);
        };
        try {
            await writeWatched(
                CONFIG,
                `engines:\n  harper: false\n  languagetool:\n    enabled: true\n    url: "${languageTool.url}"\n`,
            );
            // Markdown prints what is typed, so the quotes there are a finding.
            await underlined('written.md', 2);
            const [spacing] = await underlined('written.typ', 1);
            assert.ok(spacing);
            const uri = fixture('written.typ');
            const document = await openInEditor(uri);
            assert.strictEqual(document.getText(spacing.range), 'z.B.');
            const titles = (await codeActions(uri, spacing.range)).map(action => action.title);
            assert.ok(titles.includes('Fix: "z.~B."'), JSON.stringify(titles));
        } finally {
            await writeWatched(CONFIG, config);
            await languageTool.close();
        }
    });

    test('a region in another format gets the fixes of that format', async () => {
        const config = await read(CONFIG);
        const plain = `Fix: "z.${NO_BREAK_SPACE}B."`;
        const tie = 'Fix: "z.~B."';
        const languageTool = await startFakeLanguageTool({
            finds: [{ text: 'z.B.', ruleId: 'ABKUERZUNG_LEERZEICHEN', issueType: 'typographical', replacements: [`z.${NO_BREAK_SPACE}B.`] }],
        });
        try {
            await writeWatched(
                CONFIG,
                `engines:\n  harper: false\n  languagetool:\n    enabled: true\n    url: "${languageTool.url}"\n`,
            );
            for (const [file, fixes] of [['region.md', [plain, tie]], ['region.typ', [tie, plain]]] as const) {
                const document = await openInEditor(fixture(file));
                const found = await eventually(`a finding in and one before the region of ${file}`, () => {
                    const all = ourDiagnostics(document.uri).filter(d => d.message.includes(' on '));
                    return all.length >= 2 ? all.sort((a, b) => a.range.start.compareTo(b.range.start)) : undefined;
                }, BUDGET_MS);
                assert.deepStrictEqual(found.map(d => [d.range.start.line, document.getText(d.range)]), [[0, 'z.B.'], [3, 'z.B.']], file);
                for (const [index, fix] of fixes.entries()) {
                    const titles = (await codeActions(document.uri, found[index]!.range)).map(action => action.title);
                    assert.ok(titles.includes(fix), `${file}, finding ${index}: ${JSON.stringify(titles)}`);
                }
            }
        } finally {
            await writeWatched(CONFIG, config);
            await languageTool.close();
        }
    });

    test('a dialect and a severity work by each name the guide gives them', async () => {
        const config = await read(CONFIG);
        const document = await openInEditor(fixture('names.md'));
        const finds = (what: string, severity: vscode.DiagnosticSeverity, words: string[]): Promise<true> => eventually(what, () => {
            const found = ourDiagnostics(document.uri).sort((a, b) => a.range.start.compareTo(b.range.start));
            return JSON.stringify(found.map(d => document.getText(d.range))) === JSON.stringify(words)
                && found.every(d => d.severity === severity) || undefined;
        }, BUDGET_MS);
        const use = (dialect: string, severity: string): Promise<void> => writeWatched(
            CONFIG,
            `engines:\n  harper:\n    enabled: true\n    dialect: ${dialect}\nrules:\n  spelling.typo:\n    severity: ${severity}\ndictionaries:\n  bundled: false\n`,
        );
        try {
            await use('American', 'warning');
            await finds('the British word as a warning', vscode.DiagnosticSeverity.Warning, ['colour', 'seperate']);
            await use('Indian', 'information');
            await finds('the misspelling alone, as information', vscode.DiagnosticSeverity.Information, ['seperate']);
            await use('British', 'info');
            await finds('the same by the short name', vscode.DiagnosticSeverity.Information, ['seperate']);
        } finally {
            await writeWatched(CONFIG, config);
        }
    });

    test('A Typst sentence goes on over a tie, a dash and a bracket of its own', async () => {
        const config = await read(CONFIG);
        const languageTool = await startFakeLanguageTool({
            finds: [{ text: 'Kiwwi', ruleId: 'GERMAN_SPELLER_RULE', issueType: 'misspelling', replacements: ['Kiwi'] }],
        });
        try {
            await writeWatched(
                CONFIG,
                `engines:\n  harper: false\n  languagetool:\n    enabled: true\n    url: "${languageTool.url}"\n`,
            );
            const document = await openInEditor(fixture('shorthands.typ'));
            const [typo] = await eventually('the misspelling after the shorthands', () => {
                const found = ourDiagnostics(document.uri);
                return found.length === 1 && found[0]?.message.includes(' on ') ? found : undefined;
            }, BUDGET_MS);
            assert.ok(typo);
            assert.strictEqual(document.getText(typo.range), 'Kiwwi');
            // One sentence, read as Typst prints it.
            const sentence = `Siehe 1) Obst (§${NO_BREAK_SPACE}42), S. 5–6—oder AT&T... Dann Kiwwi.`;
            assert.ok(languageTool.read.includes(sentence), JSON.stringify(languageTool.read));
        } finally {
            await writeWatched(CONFIG, config);
            await languageTool.close();
        }
    });
});
