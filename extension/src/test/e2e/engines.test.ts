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
import { eventually, fixture, openInEditor, ourDiagnostics, writeWatched } from './helpers';

const BUDGET_MS = 45_000;
const CONFIG = '.languagecheck.yaml';
const SCRIPT = 'tools/check.sh';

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
            for (const file of ['breaks.html', 'breaks.typ']) {
                const before = languageTool.read.length;
                await openInEditor(fixture(file));
                const text = await eventually(`LanguageTool to be sent ${file}`, () =>
                    languageTool.read.slice(before).find(sent => sent.includes('late')), BUDGET_MS);
                assert.strictEqual(text.trim(), 'We sent the letter today and unbelievably late.', file);
            }
        } finally {
            await writeWatched(CONFIG, config);
            await languageTool.close();
        }
    });
});
