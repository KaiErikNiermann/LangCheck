/**
 * The config schema in `.languagecheck.yaml`, through the Red Hat YAML extension.
 *
 * VS Code has no YAML language server of its own. This suite runs with
 * `redhat.vscode-yaml` installed, which reads the `yamlValidation` entry in the
 * manifest, so it covers the path most users take to completion in the config.
 */
import * as assert from 'assert';
import * as vscode from 'vscode';

import { eventually, fixture, openInEditor } from './helpers';

const BUDGET_MS = 45_000;
const YAML_EXTENSION_ID = 'redhat.vscode-yaml';

suite('config schema (YAML)', () => {
    suiteSetup(async function () {
        this.timeout(BUDGET_MS);
        const yaml = vscode.extensions.getExtension(YAML_EXTENSION_ID);
        assert.ok(yaml, `${YAML_EXTENSION_ID} is not installed in the test instance`);
        await yaml.activate();
    });

    test('a typo and a bad value are flagged', async function () {
        this.timeout(BUDGET_MS + 10_000);
        const uri = fixture('.languagecheck.yaml');
        await openInEditor(uri);

        const messages = await eventually(
            'schema diagnostics on .languagecheck.yaml',
            () => {
                const found = vscode.languages
                    .getDiagnostics(uri)
                    .filter(d => d.source !== 'language-check')
                    .map(d => d.message);
                return found.some(m => m.includes('enabeld')) && found.some(m => m.includes('picky'))
                    ? found
                    : undefined;
            },
            BUDGET_MS,
        );
        assert.ok(messages.length >= 2, messages.join(' | '));
    });

    test('engine names are offered as completions', async function () {
        this.timeout(BUDGET_MS + 10_000);
        const document = await openInEditor(fixture('.languagecheck.yaml'));
        const position = document.positionAt(document.getText().indexOf('harper'));

        const labels = await eventually(
            'completions inside engines',
            async () => {
                const list = await vscode.commands.executeCommand<vscode.CompletionList>(
                    'vscode.executeCompletionItemProvider',
                    document.uri,
                    position,
                );
                const found = list.items.map(item =>
                    typeof item.label === 'string' ? item.label : item.label.label,
                );
                return found.some(label => label.includes('hunspell')) ? found : undefined;
            },
            BUDGET_MS,
        );
        assert.ok(labels.some(label => label.includes('vale')), labels.join(', '));
    });

    // The YAML extension writes a schema's defaults out as text, and does not
    // quote what needs it, so each key is accepted here as a user accepts it.
    test('a completed key leaves a config that is read', async function () {
        this.timeout(BUDGET_MS * 3);
        const document = await openInEditor(fixture('.languagecheck.yaml'));
        const editor = vscode.window.activeTextEditor;
        assert.ok(editor);
        const original = document.getText();
        const setText = (text: string): Thenable<boolean> =>
            editor.edit(edit => { edit.replace(new vscode.Range(0, 0, document.lineCount, 0), text); });
        const complete = (at: vscode.Position): Thenable<vscode.CompletionList> =>
            vscode.commands.executeCommand<vscode.CompletionList>('vscode.executeCompletionItemProvider', document.uri, at);
        const labelOf = (item: vscode.CompletionItem): string =>
            typeof item.label === 'string' ? item.label : item.label.label;

        const flagged: string[] = [];
        try {
            for (const [parent, expected] of [['', 'exclude (built-in list)'], ['engines:\n  ', 'languagetool']] as const) {
                await setText(parent);
                const at = document.positionAt(parent.length);
                const items = await eventually(
                    `completions after ${JSON.stringify(parent)}`,
                    async () => {
                        const list = await complete(at);
                        return list.items.some(item => labelOf(item) === expected) ? list.items : undefined;
                    },
                    BUDGET_MS,
                );
                const keys = items.filter(i => i.kind === vscode.CompletionItemKind.Property || labelOf(i) === expected);
                for (const item of keys) {
                    await setText(parent);
                    assert.ok(item.insertText instanceof vscode.SnippetString, labelOf(item));
                    await editor.insertSnippet(item.insertText, at);
                    // A key nobody knows, whose own mark says that this text has been validated.
                    const marker = `unknown_${labelOf(item).replaceAll(/\W/g, '')}`;
                    const inserted = document.getText().trimEnd();
                    await setText(`${inserted}\n${marker}: 1\n`);
                    const messages = await eventually(
                        `diagnostics after completing ${labelOf(item)}:\n${inserted}`,
                        () => {
                            const found = vscode.languages.getDiagnostics(document.uri)
                                .filter(d => d.source !== 'language-check')
                                .map(d => d.message);
                            return found.some(m => m.includes(marker)) ? found : undefined;
                        },
                        BUDGET_MS,
                    );
                    // `rules:` on its own is a table still to be filled in, and is read as an empty one.
                    if (/^\w+:$/.test(inserted)) continue;
                    flagged.push(...messages.filter(m => !m.includes(marker)).map(m => `${m}\n${inserted}`));
                }
            }
        } finally {
            await setText(original);
            await document.save();
        }
        assert.deepStrictEqual(flagged, []);
    });
});
