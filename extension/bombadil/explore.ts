/**
 * Bombadil acting at random on a real VS Code window with this extension in
 * it, once per check trigger. A local run before a release, not part of CI.
 *
 * EXPLORE_SECONDS sets how long it acts on each window.
 */
import { expect, test, type Page } from '@playwright/test';
import { execFileSync, spawn } from 'node:child_process';
import * as fs from 'node:fs';
import { createServer, type AddressInfo } from 'node:net';
import * as path from 'node:path';
import { launchVSCode, waitForSquiggles } from '../src/test/ui/vscodeWindow';
import { startProxy } from './cdpProxy.ts';
import { COMMAND_KEYS, keybindings } from './keys.ts';
import { readEditor, type EditorView } from './readEditor.ts';
import type { Trigger } from './words.ts';

const SECONDS = Number(process.env['EXPLORE_SECONDS'] ?? '300');
if (!Number.isFinite(SECONDS) || SECONDS < 10) {
    throw new Error(`EXPLORE_SECONDS is "${process.env['EXPLORE_SECONDS'] ?? ''}": give a number of seconds, 10 or more.`);
}
const CLI = path.resolve(__dirname, '../../rust-core/target/release/language-check');

async function freePort(): Promise<number> {
    const server = createServer();
    await new Promise<void>(resolve => { server.listen(0, '127.0.0.1', resolve); });
    const { port } = server.address() as AddressInfo;
    await new Promise(resolve => { server.close(resolve); });
    return port;
}

/** Runs Bombadil against the window, its output going to `log`, and returns its exit code. */
async function explore(url: string, debuggingPort: number, output: string): Promise<number | null> {
    const proxy = await startProxy(debuggingPort);
    const log = fs.openSync(path.join(output, 'bombadil.log'), 'w');
    try {
        const child = spawn(path.join(__dirname, 'node_modules/.bin/bombadil'), [
            'browser', 'test-external', '--remote-debugger', proxy.url,
            '--exit-on-violation', '--time-limit', `${String(SECONDS)}s`, '--instrument-javascript', '',
            '--width', '1280', '--height', '900',
            '--output-path', path.join(output, 'trace'), '--output-path-overwrite',
            url.replace('vscode-file:', 'http:'), path.join(__dirname, 'editor.spec.ts'),
        ], { stdio: ['ignore', log, log] });
        return await new Promise((resolve, reject) => {
            child.on('error', reject);
            child.on('exit', resolve);
        });
    } finally {
        fs.closeSync(log);
        proxy.close();
    }
}

type Span = { line: number; start: number; end: number };

/** Spans of one severity as VS Code draws them, touching and overlapping ones as one, in reading order. */
function drawn(severity: string, spans: readonly Span[], lines: readonly string[]): string[] {
    const merged: Span[] = [];
    for (const span of spans.toSorted((a, b) => a.line - b.line || a.start - b.start)) {
        const last = merged.at(-1);
        if (last?.line === span.line && span.start <= last.end) last.end = Math.max(last.end, span.end);
        else merged.push({ ...span });
    }
    return merged.map(({ line, start, end }) => `${severity} ${String(line + 1)}:${String(start + 1)} "${lines[line]?.slice(start, end) ?? ''}"`);
}

/** The marks on screen and the findings the command line gives for the same file, in one form. */
async function compareWithCli(page: Page, workspace: string): Promise<{ shown: string[]; expected: string[] }> {
    const { file, marks, lines } = await page.evaluate(readEditor as () => EditorView);
    const report = execFileSync(CLI, ['check', file, '--format', 'json'], { cwd: workspace, encoding: 'utf8' });
    const findings = (JSON.parse(report) as { line: number; column: number; end_line: number; end_column: number; severity: string }[])
        // One over several lines is drawn on each of them.
        .flatMap(f => lines.slice(f.line - 1, f.end_line).map((text, i) => ({
            line: f.line - 1 + i,
            start: i === 0 ? f.column - 1 : 0,
            end: f.line + i === f.end_line ? f.end_column - 1 : text.length,
            warning: f.severity === 'warning',
        })))
        .filter(({ start, end }) => start < end);
    const spans = marks.map(m => ({ line: m.line, start: m.column, end: m.column + m.text.length, warning: m.severity === 'warning' }));
    const inOneForm = (all: typeof spans) => [
        ...drawn('warning', all.filter(s => s.warning), lines),
        ...drawn('other', all.filter(s => !s.warning), lines),
    ];
    return { shown: inOneForm(spans), expected: inOneForm(findings) };
}

for (const trigger of ['onChange', 'onSave'] satisfies Trigger[]) {
    test(`holds with check.trigger ${trigger}`, async () => {
        test.setTimeout((SECONDS + 120) * 1000);
        const output = path.resolve(__dirname, '../.vscode-test/explore-logs', trigger);
        fs.mkdirSync(output, { recursive: true });
        const debuggingPort = await freePort();
        const { app, page, workspace } = await launchVSCode(path.join(__dirname, 'fixture'), 'first.md', {
            alsoOpen: ['second.md'],
            args: [`--remote-debugging-port=${String(debuggingPort)}`],
            keybindings: keybindings(),
            settings: {
                'languageCheck.check.trigger': trigger,
                'workbench.startupEditor': 'none',
                'workbench.sideBar.visible': false,
                'editor.minimap.enabled': false,
                'editor.wordBasedSuggestions': 'off',
                'editor.inlineSuggest.enabled': false,
                'editor.autoIndent': 'none',
                'editor.trimAutoWhitespace': false,
                // VS Code wraps Markdown whatever the general setting says, and
                // a wrapped line would be read as two.
                '[markdown]': { 'editor.wordWrap': 'off', 'editor.quickSuggestions': { other: 'off', comments: 'off', strings: 'off' } },
                'files.autoSave': 'off',
                // Its "Fix" answers the fix key wherever this extension offers none.
                'chat.disableAIFeatures': true,
                'git.openRepositoryInParentFolders': 'never',
            },
        });
        try {
            await waitForSquiggles(page);
            await page.locator('.editor-group-container .view-lines').first().click();
            await page.evaluate(value => { document.documentElement.dataset['lcTrigger'] = value; }, trigger);

            const exit = await explore(page.url(), debuggingPort, output);
            const counts = await page.evaluate(() => (window as { lcRun?: { counts: Record<string, number> } }).lcRun?.counts ?? {});
            console.log(`${trigger}:`, counts);
            expect(exit, `see ${path.join(output, 'bombadil.log')}`).toBe(0);

            // Whatever state the run ended in, a saved file is marked as the command line reports it.
            for (const _ of ['one file', 'the other']) {
                await page.keyboard.press('Escape');
                await page.keyboard.press(COMMAND_KEYS.save.key.toUpperCase());
                await expect(async () => {
                    const { shown, expected } = await compareWithCli(page, workspace);
                    expect(shown).toEqual(expected);
                }).toPass({ timeout: 20_000 });
                await page.keyboard.press(COMMAND_KEYS.otherFile.key.toUpperCase());
            }
            // Nothing the run can do touches the project's own files.
            expect(fs.existsSync(path.join(workspace, '.languagecheck/dictionary.txt'))).toBe(false);
            expect(fs.readFileSync(path.join(workspace, '.languagecheck.yaml'), 'utf8'))
                .toBe(fs.readFileSync(path.join(__dirname, 'fixture/.languagecheck.yaml'), 'utf8'));
            for (const premise of ['rests over a typo', 'rests with hints', 'fixes applied', 'fixes undone']) {
                expect(counts[premise] ?? 0, `the run never got to: ${premise}`).toBeGreaterThan(0);
            }
        } finally {
            await app.close();
        }
    });
}
