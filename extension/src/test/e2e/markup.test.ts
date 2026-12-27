/**
 * Prose with markup in it, in the editor.
 *
 * What stands in a sentence must not cut it in two, and a word that touches
 * markup is still a word. The Rust tests hold the extraction to this; here it
 * is what a reader sees drawn, at the right place, in each file type.
 */
import * as assert from 'node:assert';
import * as vscode from 'vscode';

import { eventually, fixture, openInEditor, ourDiagnostics, writeWatched } from './helpers';

const BUDGET_MS = 45_000;

/** The text under each finding whose message matches, in document order. */
function marked(document: vscode.TextDocument, message: RegExp): string[] {
    return ourDiagnostics(document.uri)
        .filter(d => message.test(d.message))
        .sort((a, b) => a.range.start.compareTo(b.range.start))
        .map(d => document.getText(d.range));
}

suite('prose across markup', () => {
    for (const [file, sentences] of [['sentences.typ', 10], ['sentences.md', 5], ['sentences.tex', 5]] as const) {
        test(`${file}: every long sentence is marked from its start to its end`, async () => {
            const document = await openInEditor(fixture(file));
            await eventually(`findings in ${file}`, () => ourDiagnostics(document.uri).length > 0, BUDGET_MS);
            const found = marked(document, /words long/u);
            const whole = found.filter(text => text.startsWith('The reader') && text.endsWith('until the end.'));
            assert.strictEqual(whole.length, sentences, JSON.stringify(found));
            assert.strictEqual(found.length, sentences, JSON.stringify(found));
        });
    }

    for (const file of ['words.md', 'words.typ', 'words.tex', 'words.html']) {
        test(`${file}: a misspelling that touches markup is marked, a fragment is not`, async () => {
            const document = await openInEditor(fixture(file));
            await eventually(`findings in ${file}`, () => ourDiagnostics(document.uri).length > 0, BUDGET_MS);
            assert.deepStrictEqual(marked(document, /spell|Did you mean/u), ['recieve', 'seperate']);
        });
    }

    test('a misspelling in a region inside a region is marked once', async () => {
        const document = await openInEditor(fixture('regions.md'));
        await eventually('findings in regions.md', () => ourDiagnostics(document.uri).length > 0, BUDGET_MS);
        assert.deepStrictEqual(marked(document, /spell|Did you mean/u), ['recieve', 'seperate', 'occured']);
    });

    test('listing a Typst function as an aside takes its text out of the sentence at once', async () => {
        const original = Buffer.from(await vscode.workspace.fs.readFile(fixture('.languagecheck.yaml'))).toString('utf8');
        const document = await openInEditor(fixture('functions.typ'));
        const length = async (what: string, not?: number): Promise<number> => eventually(what, () => {
            const finding = ourDiagnostics(document.uri).find(d => d.message.includes('words long'));
            const words = Number(/\d+/u.exec(finding?.message ?? '')?.[0] ?? 0);
            return words > 0 && words !== not ? words : undefined;
        }, BUDGET_MS);

        const inline = await length('the sentence with the note in it');
        try {
            await writeWatched('.languagecheck.yaml', `${original}typst:\n  aside_functions: [sidenote]\n`);
            // "see the last chapter"
            assert.strictEqual(inline - await length('the sentence without the note', inline), 4);
        } finally {
            await writeWatched('.languagecheck.yaml', original);
        }
        assert.strictEqual(await length('the note back in the sentence', inline - 4), inline);
    });
});
