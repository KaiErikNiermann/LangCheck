/**
 * `exclude`, in the editor.
 *
 * It used to govern the background indexer and nothing else, so a file in an
 * excluded path was skipped while indexing and checked the moment someone
 * opened it. That is the worst of both: the setting appears to do nothing, and
 * the two halves of the same tool disagree about which files this project
 * checks.
 *
 * Excluding means no diagnostics at all -- not fewer, not quieter.
 */
import * as assert from 'assert';
import * as vscode from 'vscode';

import { eventually, fixture, openInEditor, ourDiagnostics, writeWatched } from './helpers';

const BUDGET_MS = 45_000;

suite('excluded paths', () => {
    suiteSetup(async function () {
        this.timeout(60_000);
        const extension = vscode.extensions.getExtension('KaiErikNiermann.language-check');
        assert.ok(extension);
        await extension.activate();
    });

    test('a document outside the excluded paths is checked', async function () {
        this.timeout(BUDGET_MS + 15_000);
        // The anchor for the test below: without this, "no diagnostics" in an
        // excluded file would also be what a broken checker looks like.
        const uri = fixture('kept.md');
        await openInEditor(uri);
        await eventually(
            'the ordinary document to be checked',
            () => (ourDiagnostics(uri).length > 0 ? true : undefined),
            BUDGET_MS,
        );
    });

    test('an excluded document is never checked, not even once', async function () {
        this.timeout(BUDGET_MS + 30_000);
        const kept = fixture('kept.md');
        const excluded = fixture('drafts/skipped.md');

        await openInEditor(kept);
        await eventually(
            'the ordinary document to be checked first, so the core is known to be up',
            () => (ourDiagnostics(kept).length > 0 ? true : undefined),
            BUDGET_MS,
        );

        const document = await openInEditor(excluded);
        // Sampled rather than read once. An exclusion applied after the
        // diagnostics were published would show as a flash, and a single look
        // after a delay would miss it.
        let everReported = false;
        const watching = setInterval(() => {
            if (ourDiagnostics(excluded).length > 0) everReported = true;
        }, 15);
        try {
            await new Promise(resolve => setTimeout(resolve, 8_000));
        } finally {
            clearInterval(watching);
        }

        assert.strictEqual(
            everReported,
            false,
            'a document under an excluded path was checked',
        );
        assert.ok(
            document.getText().includes('recieve'),
            'the fixture no longer contains the typo, so the test proves nothing',
        );
    });

    test('editing an excluded document does not start checking it', async function () {
        this.timeout(BUDGET_MS + 30_000);
        // The open path and the change path are different entry points, and
        // only one of them was being tested above.
        const excluded = fixture('drafts/skipped.md');
        const document = await openInEditor(excluded);
        const editor = await vscode.window.showTextDocument(document);

        try {
            await editor.edit(edit => {
                edit.insert(new vscode.Position(0, 0), 'Another seperate typo.\n\n');
            });
            await vscode.commands.executeCommand('language-check.checkDocument');
            await new Promise(resolve => setTimeout(resolve, 5_000));

            assert.deepStrictEqual(
                ourDiagnostics(excluded).map(d => d.message),
                [],
                'editing an excluded document started checking it',
            );
        } finally {
            await vscode.commands.executeCommand('workbench.action.files.revert');
        }
    });

    // Opening a panel checks the document in front of it, and did so without
    // asking whether that is a kind of file this extension checks: the core
    // read any YAML as Markdown, the config included.
    for (const [panel, command] of [
        ['the Inspector', 'language-check.openInspector'],
        ['SpeedFix', 'language-check.openSpeedFix'],
    ] as const) {
        for (const name of ['.languagecheck.yaml', 'other.yaml']) {
            test(`opening ${panel} over ${name} does not check it`, async function () {
                this.timeout(BUDGET_MS + 30_000);
                const kept = fixture('kept.md');
                await vscode.commands.executeCommand('workbench.action.closeAllEditors');
                await openInEditor(kept);
                await eventually(
                    'the ordinary document to be checked first, so the core is known to be up',
                    () => (ourDiagnostics(kept).length > 0 ? true : undefined),
                    BUDGET_MS,
                );

                const uri = fixture(name);
                await openInEditor(uri);
                await vscode.commands.executeCommand(command);
                await new Promise(resolve => setTimeout(resolve, 5_000));

                assert.deepStrictEqual(ourDiagnostics(uri).map(d => d.message), []);
            });
        }
    }

    test('the config is not checked when asked to either', async function () {
        this.timeout(BUDGET_MS);
        const uri = fixture('.languagecheck.yaml');
        await openInEditor(uri);
        await vscode.commands.executeCommand('language-check.checkDocument');
        assert.deepStrictEqual(ourDiagnostics(uri).map(d => d.message), []);
    });

    test('Exclude Current File has reloaded by the time the command returns', async function () {
        this.timeout(BUDGET_MS + 30_000);
        // The command announced the reload and returned without waiting for
        // it, so a failed reload was an unhandled rejection and a caller that
        // awaited the command still saw the file's old diagnostics.
        const uri = fixture('byCommand.md');
        const configUri = fixture('.languagecheck.yaml');
        const original = await vscode.workspace.fs.readFile(configUri);
        await openInEditor(uri);
        await eventually(
            'the document to be checked before it is excluded',
            () => (ourDiagnostics(uri).length > 0 ? true : undefined),
            BUDGET_MS,
        );

        try {
            await vscode.commands.executeCommand('language-check.excludeCurrentFile');

            // Read once, straight after the command: no polling, or a reload
            // still running in the background would pass as well.
            assert.deepStrictEqual(
                ourDiagnostics(uri).map(d => d.message),
                [],
                'the command returned before its reload had cleared the excluded file',
            );
            const config = Buffer.from(await vscode.workspace.fs.readFile(configUri)).toString('utf8');
            assert.ok(config.includes('byCommand.md'), `the file was not added to exclude:\n${config}`);
        } finally {
            await writeWatched(configUri, original);
        }
    });
});

