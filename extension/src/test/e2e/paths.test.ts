/**
 * Which files are checked, by every way there is to check them.
 *
 * A file is opened, the workspace is checked, or the command line is run, and
 * each finds its files by a road of its own. The config is one, so the answer
 * has to be: one table of patterns is held against all three. The names are
 * the ones that go wrong: a space, an umlaut, brackets, a folder with a dot,
 * an extension in capitals, two folders deep.
 */
import * as assert from 'node:assert';
import { execFileSync } from 'node:child_process';
import * as fs from 'node:fs';
import * as path from 'node:path';
import * as vscode from 'vscode';

import { eventually, fixture, fixtureRoot, openInEditor, ourDiagnostics, writeWatched } from './helpers';

const BUDGET_MS = 60_000;
const CONFIG = '.languagecheck.yaml';
const BASE = 'engines:\n  harper: true\n  spell_language: "en-US"\n';

const README = 'README.MD';
const OVERVIEW = 'Größe/Übersicht.md';
const CHAPTER = 'Größe/Kapitel 1/Über uns.md';
const DRAFT = 'notes [draft]/a{1}.md';
const TOP = 'docs/top.md';
const LOW = 'docs/deep/low.md';
const LOW_TEX = 'docs/deep/low.tex';
const HIDDEN = '.hidden/secret.md';
/** A name that a pattern with many stars can be tried on in very many ways. */
const LONG = `${'a'.repeat(40)}.md`;
const MANY_STARS = `${'*a'.repeat(24)}b.md`;
/** In a folder that is excluded without a word in the config. */
const VENDORED = 'vendor/lib.md';

/** Each has one misspelling, so what is checked has a finding. */
const CHECKED = [README, OVERVIEW, CHAPTER, DRAFT, TOP, LOW, LOW_TEX, HIDDEN, LONG];
const without = (...files: string[]): string[] => CHECKED.filter(file => !files.includes(file));
const list = (key: string, patterns: string[]): string => `${key}: ${JSON.stringify(patterns)}\n`;
const include = (...patterns: string[]): string => list('include', patterns);
const exclude = (...patterns: string[]): string => list('exclude', patterns);

/** What the config says, and the files that are then checked. */
const CASES: [config: string, files: string[]][] = [
    ['', CHECKED],
    [include('docs'), [TOP, LOW, LOW_TEX]],
    [include('docs/*.md'), [TOP]],
    [include('docs/**/*.md'), [TOP, LOW]],
    [include('**/deep/*.{md,tex}', 'README.*'), [LOW, LOW_TEX, README]],
    [include('Größe/Kapitel 1', 'Gr??e/[ÄÖÜ]*.md'), [OVERVIEW, CHAPTER]],
    [include('notes [[]draft[]]/a[{]1[}].md', '.hidden'), [DRAFT, HIDDEN]],
    [include('docs') + exclude('docs/deep/*.tex'), [TOP, LOW]],
    [exclude('**/deep', 'Größe/*', '.hidden/**'), [README, DRAFT, TOP, LONG]],
    [exclude(MANY_STARS), CHECKED],
    ['file_types: [tex]\n', [LOW_TEX]],
    [`file_types: [md]\n${exclude('*.md')}`, without(LOW_TEX, LONG)],
];

const sorted = (files: Iterable<string>): string[] => [...files].sort((a, b) => a.localeCompare(b));

/** The files of the workspace that have a finding. */
function reported(): string[] {
    const files = vscode.languages.getDiagnostics()
        .filter(([, found]) => found.some(d => d.source === 'language-check' && /recieve|spell|Did you mean/iu.test(d.message)))
        .map(([uri]) => path.relative(fixtureRoot(), uri.fsPath).split(path.sep).join('/').normalize('NFC'));
    return sorted(files.filter(file => file !== CONFIG));
}

/** Wait until `look` leaves findings in just these files. */
async function settles(what: string, files: string[], look: () => Promise<unknown>): Promise<void> {
    let last: string[] = [];
    let right = 0;
    try {
        await eventually(what, async () => {
            await look();
            last = reported();
            right = JSON.stringify(last) === JSON.stringify(sorted(files)) ? right + 1 : 0;
            // Once could be before a file that should not be checked was.
            return right > 1 || undefined;
        }, BUDGET_MS, 750);
    } catch {
        assert.deepStrictEqual(last, sorted(files), what);
    }
}

const openEach = async (): Promise<void> => {
    for (const file of [...CHECKED, VENDORED]) await openInEditor(fixture(file));
};
const checkWorkspace = (): Thenable<unknown> => vscode.commands.executeCommand('language-check.checkWorkspace');
const closeAll = (): Thenable<unknown> => vscode.commands.executeCommand('workbench.action.closeAllEditors');

/** The command line, built beside the server this window runs. */
function cli(...args: string[]): string {
    const extension = vscode.extensions.getExtension('KaiErikNiermann.language-check');
    assert.ok(extension);
    const name = process.platform === 'win32' ? 'language-check.exe' : 'language-check';
    const built = ['release', 'debug'].map(profile => path.join(extension.extensionPath, '..', 'rust-core', 'target', profile, name));
    const binary = built.find(file => fs.existsSync(file));
    assert.ok(binary, `no command line at ${built.join(' or ')}`);
    return execFileSync(binary, args, { cwd: fixtureRoot(), encoding: 'utf8', timeout: 30_000 });
}

function checkedByCli(target = '.'): string[] {
    const found = JSON.parse(cli('check', target, '--format', 'json')) as { file: string }[];
    return sorted(new Set(found.map(({ file }) => file.replaceAll('\\', '/').normalize('NFC'))));
}

suite('the files that are checked', () => {
    suiteSetup(async function () {
        this.timeout(90_000);
        const extension = vscode.extensions.getExtension('KaiErikNiermann.language-check');
        assert.ok(extension);
        await extension.activate();
    });

    suiteTeardown(async () => {
        await writeWatched(CONFIG, BASE);
    });

    for (const [config, files] of CASES) {
        const name = config.trim().replaceAll('\n', ', ') || 'nothing said';

        test(`${name}: in an editor`, async () => {
            await closeAll();
            await writeWatched(CONFIG, BASE + config);
            await settles('findings in the open documents', files, openEach);
        });

        test(`${name}: with Check Workspace and on the command line`, async () => {
            await closeAll();
            await writeWatched(CONFIG, BASE + config);
            await settles('findings after Check Workspace', files, async () => { await checkWorkspace(); });
            assert.deepStrictEqual(checkedByCli(), sorted(files));
        });
    }

    test('Exclude Current File leaves out that file and no other', async () => {
        try {
            await closeAll();
            await writeWatched(CONFIG, BASE);
            const left = new Set(CHECKED);
            for (const file of [DRAFT, CHAPTER, HIDDEN, README]) {
                await settles(`${file} to be checked`, [...left], openEach);
                await openInEditor(fixture(file));
                await vscode.commands.executeCommand('language-check.excludeCurrentFile');
                left.delete(file);
                await settles(`${file} to be left out`, [...left], openEach);
                assert.deepStrictEqual(checkedByCli(), sorted(left));
            }
        } finally {
            await writeWatched(CONFIG, BASE);
        }
    });

    test('a file made, renamed and deleted is checked where the config has it', async () => {
        const made = fixture('docs/made here.md');
        const moved = fixture('docs/deep/made here.md');
        try {
            await closeAll();
            await writeWatched(CONFIG, BASE + include('docs/*.md'));
            await writeWatched(made, 'We recieve it.\n');
            await settles('the new file', [TOP, 'docs/made here.md'], async () => { await checkWorkspace(); });

            await openInEditor(made);
            const rename = new vscode.WorkspaceEdit();
            rename.renameFile(made, moved);
            assert.ok(await vscode.workspace.applyEdit(rename));
            await settles('the file in a folder that is not included', [TOP], async () => {
                await openInEditor(moved);
                await checkWorkspace();
            });
            assert.deepStrictEqual(checkedByCli(), [TOP]);

            await writeWatched(CONFIG, BASE + include('docs/**/*.md'));
            await settles('the file where it is now', [TOP, LOW, 'docs/deep/made here.md'], async () => {
                await openInEditor(moved);
                await checkWorkspace();
            });
            await vscode.workspace.fs.delete(moved);
            // The tab stays, struck through, and so does what is marked in it.
            await settles('the findings of the open tab', [TOP, LOW, 'docs/deep/made here.md'], async () => { /* No check. */ });
            await closeAll();
            await settles('nothing left of the deleted file', [TOP, LOW], async () => { /* No check: the findings go by themselves. */ });
        } finally {
            for (const file of [made, moved]) fs.rmSync(file.fsPath, { force: true });
            await writeWatched(CONFIG, BASE);
        }
    });

    test('the findings of a deleted folder go with it', async () => {
        const folder = fixture('docs/old');
        const files = ['docs/old/a.md', 'docs/old/deeper/b.md'];
        try {
            await closeAll();
            await writeWatched(CONFIG, BASE + include('docs/old', 'docs/*.md'));
            for (const file of files) {
                fs.mkdirSync(path.dirname(fixture(file).fsPath), { recursive: true });
                fs.writeFileSync(fixture(file).fsPath, 'We recieve it.\n');
            }
            await settles('the files of the folder', [TOP, ...files], async () => { await checkWorkspace(); });
            await vscode.workspace.fs.delete(folder, { recursive: true });
            await settles('nothing left of the folder', [TOP], async () => { /* No check. */ });
        } finally {
            fs.rmSync(folder.fsPath, { recursive: true, force: true });
            await writeWatched(CONFIG, BASE);
        }
    });

    test('the findings of an untitled document go when it is closed, and not when its language is changed', async () => {
        await closeAll();
        const document = await vscode.workspace.openTextDocument({ language: 'markdown', content: 'We recieve it.\n' });
        const found = () => ourDiagnostics(document.uri).length;
        const shown = () => (found() > 0 ? true : undefined);
        try {
            await vscode.window.showTextDocument(document);
            await vscode.commands.executeCommand('language-check.checkDocument');
            await eventually('the untitled document to be checked', shown, BUDGET_MS);
            // VS Code closes the document and opens it again.
            await vscode.languages.setTextDocumentLanguage(document, 'html');
            await new Promise(resolve => setTimeout(resolve, 1_000));
            assert.ok(found() > 0, 'the findings went with a change of language');
        } finally {
            await vscode.commands.executeCommand('workbench.action.revertAndCloseActiveEditor');
        }
        await eventually('the findings of the closed document to go', () => (found() === 0 ? true : undefined), BUDGET_MS);
    });

    test('a link to a folder above is not followed round and round', async function () {
        // Windows makes links only for an administrator.
        if (process.platform === 'win32') this.skip();
        const link = fixture('docs/up').fsPath;
        fs.symlinkSync('..', link);
        try {
            await closeAll();
            await writeWatched(CONFIG, BASE + include('docs'));
            await settles('each file once', [TOP, LOW, LOW_TEX], async () => { await checkWorkspace(); });
            assert.deepStrictEqual(checkedByCli(), sorted([TOP, LOW, LOW_TEX]));
        } finally {
            fs.unlinkSync(link);
            await writeWatched(CONFIG, BASE);
        }
    });

    test('the command line takes a path however it is written', async () => {
        await writeWatched(CONFIG, BASE + include('docs/*.md', 'Größe'));
        for (const target of ['docs', './docs/', 'Größe/../docs', fixture('docs').fsPath]) {
            const files = checkedByCli(target);
            assert.strictEqual(files.length, 1, `${target}: ${files.join(', ')}`);
            assert.ok(files[0]?.endsWith(TOP), `${target}: ${files.join(', ')}`);
        }
        assert.deepStrictEqual(checkedByCli('Größe/Kapitel 1'), [CHAPTER]);
        assert.deepStrictEqual(checkedByCli(LOW), []);
    });
});
