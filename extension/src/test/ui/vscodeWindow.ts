/**
 * Driving a real VS Code window for the UI tests.
 *
 * The extension-host e2e suite cannot see into a webview: it runs beside the
 * extension, while the webview renders in the window, two iframes deep. This
 * launches VS Code as an Electron app under Playwright instead, the way VS
 * Code's own smoke tests do, so a test can read the panel and type into it.
 */
import { _electron as electron, type ElectronApplication, type FrameLocator, type Page } from '@playwright/test';
import { downloadAndUnzipVSCode } from '@vscode/test-electron';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';

const EXTENSION_ROOT = path.resolve(__dirname, '../../..');

export interface VSCodeWindow {
    readonly app: ElectronApplication;
    readonly page: Page;
    /** The throwaway copy of the fixture the window has open. */
    readonly workspace: string;
}

export interface LaunchOptions {
    /** Further files to open, in tabs before the first. */
    readonly alsoOpen?: readonly string[];
    /** Further command line arguments. */
    readonly args?: readonly string[];
    /** The throwaway profile's user settings and keybindings. */
    readonly settings?: Readonly<Record<string, unknown>>;
    readonly keybindings?: readonly unknown[];
}

/**
 * Open a fresh copy of a fixture (a name under src/test/fixtures, or an
 * absolute path) in a new VS Code window, with this extension loaded from
 * source and every other extension off, and `open` in an editor.
 */
export async function launchVSCode(fixture: string, open: string, options: LaunchOptions = {}): Promise<VSCodeWindow> {
    // The same build the e2e suite downloaded; this only fetches if missing.
    const executablePath = await downloadAndUnzipVSCode({ cachePath: path.join(EXTENSION_ROOT, '.vscode-test') });
    const workspace = fs.mkdtempSync(path.join(os.tmpdir(), 'lc-ui-workspace-'));
    fs.cpSync(path.resolve(EXTENSION_ROOT, 'src/test/fixtures', fixture), workspace, { recursive: true });
    const userData = fs.mkdtempSync(path.join(os.tmpdir(), 'lc-ui-user-'));
    for (const [name, content] of [['settings.json', options.settings], ['keybindings.json', options.keybindings]] as const) {
        if (content === undefined) continue;
        fs.mkdirSync(path.join(userData, 'User'), { recursive: true });
        fs.writeFileSync(path.join(userData, 'User', name), JSON.stringify(content));
    }

    const app = await electron.launch({
        executablePath,
        args: [
            workspace,
            ...[...(options.alsoOpen ?? []), open].map(file => path.join(workspace, file)),
            `--extensionDevelopmentPath=${EXTENSION_ROOT}`,
            '--disable-extensions',
            `--user-data-dir=${userData}`,
            '--skip-welcome',
            '--skip-release-notes',
            '--disable-workspace-trust',
            '--new-window',
            ...(options.args ?? []),
        ],
        timeout: 60_000,
    });
    // About 27 MB for each window, which the OS's temp directory would keep.
    app.on('close', () => {
        for (const dir of [workspace, userData]) fs.rmSync(dir, { recursive: true, force: true, maxRetries: 5 });
    });
    const page = await app.firstWindow();
    await page.locator('.monaco-workbench').waitFor({ timeout: 60_000 });
    return { app, page, workspace };
}

/** Wait until the editor draws at least one of this extension's squiggles. */
export async function waitForSquiggles(page: Page): Promise<void> {
    await page.locator('.squiggly-warning, .squiggly-error, .squiggly-info').first().waitFor({ timeout: 60_000 });
}

/**
 * Wait until the extension runs, where there are no squiggles to wait for: the
 * palette does not take up commands that are registered after it is opened.
 */
export async function waitForExtension(page: Page): Promise<void> {
    await page.locator('.statusbar-item[aria-label*="Click to change language"]').waitFor({ timeout: 60_000 });
}

/** Run a command by its palette title, as a user would. */
export async function runCommand(page: Page, title: string): Promise<void> {
    await page.keyboard.press('F1');
    // From a webview the key takes a detour through the extension host's frame,
    // and what is typed before the palette has focus goes to the webview.
    await page.locator('.quick-input-widget input:focus').waitFor();
    await page.keyboard.type(title);
    // Enter does nothing while the list is still being searched.
    await page.locator('.quick-input-widget .monaco-list-row.focused', { hasText: title }).waitFor();
    await page.keyboard.press('Enter');
}

/**
 * The document inside the open webview: VS Code's host iframe, then the page
 * it loads. The tests open one panel at a time, so there is only one.
 */
export function webview(page: Page): FrameLocator {
    return page.frameLocator('iframe.webview.ready').frameLocator('iframe#active-frame');
}

/**
 * Open SpeedFix and give its document keyboard focus.
 *
 * Focused by clicking the counter, which does nothing: clicking the panel's
 * middle lands on whichever suggestion button is there and applies it, and
 * the shortcut legend holds the button that opens the key list.
 */
export async function openSpeedFix(page: Page): Promise<FrameLocator> {
    await runCommand(page, 'Language Check: Open SpeedFix');
    const panel = webview(page);
    await panel.locator('.progress-text').click({ timeout: 30_000 });
    return panel;
}

/** Open the Inspector and wait for its tab bar. */
export async function openInspector(page: Page): Promise<FrameLocator> {
    await runCommand(page, 'Language Check: Open Inspector');
    const panel = webview(page);
    await panel.locator('.tab-bar').waitFor({ timeout: 30_000 });
    return panel;
}

/** What is on the system clipboard, read in VS Code's main process. */
export async function clipboardText(window: VSCodeWindow): Promise<string> {
    return window.app.evaluate(({ clipboard }) => clipboard.readText());
}

/**
 * The text of the first editor, as rendered (blank lines collapse), without
 * the inlay hints: VS Code draws those as injected text, spans of a
 * `dyn-rule-*` class among the document's own.
 */
export async function editorText(page: Page): Promise<string> {
    const text = await page.locator('.editor-group-container .view-lines').first().evaluate(lines => {
        const copy = lines.cloneNode(true) as typeof lines;
        for (const injected of copy.querySelectorAll('[class*="dyn-rule-"]')) injected.remove();
        // innerText needs layout, which a detached copy does not have.
        return [...copy.querySelectorAll('.view-line')].map(line => line.textContent ?? '').join('\n');
    });
    return text.replace(/\u00a0/g, ' ');
}

/**
 * Click into the first editor, and have it stay the active one.
 *
 * A webview looks for the focus every 250 ms and reports it then, and VS Code
 * makes its group the active one even if the focus has left it since. The
 * editor clicked would have the keyboard and not be active: what is typed goes
 * to it, and Ctrl+S to the panel. So a report still to come is waited for, by
 * the clock of the page that sends it.
 */
export async function clickEditor(page: Page): Promise<void> {
    const webviews = page.locator('iframe.webview.ready');
    if (await webviews.count() > 0) {
        await webviews.first().contentFrame().locator('html').evaluate(() => new Promise(resolve => setTimeout(resolve, 300)));
    }
    await page.locator('.editor-group-container .view-lines').first().click();
}

/** Type at the end of the first editor, as a user would, moving focus there. */
export async function typeAtEnd(page: Page, text: string): Promise<void> {
    await clickEditor(page);
    await page.keyboard.press('Control+End');
    await page.keyboard.type(text);
}

/** Replace everything in the first editor by typing, moving focus there. */
export async function replaceText(page: Page, text: string): Promise<void> {
    await clickEditor(page);
    await page.keyboard.press('Control+a');
    await page.keyboard.type(text);
}
