/**
 * Shared waiting for the end-to-end tests.
 *
 * Everything the extension does after a document opens is asynchronous and
 * none of it is awaitable from outside: a check is fired from an event
 * handler, crosses a subprocess boundary and comes back to a diagnostic
 * collection. A test therefore polls, and the only honest thing it can assert
 * is "within this long". The timeouts here are the budget the feature is held
 * to, so raising one is a decision about the product, not a test fix.
 */
import * as assert from 'assert';
import * as vscode from 'vscode';
import * as path from 'path';

/** The workspace the tests run against, as `.vscode-test.mjs` opened it. */
export function fixtureRoot(): string {
    const folder = vscode.workspace.workspaceFolders?.[0];
    if (!folder) throw new Error('no workspace folder: the runner opened none');
    return folder.uri.fsPath;
}

export function fixture(name: string): vscode.Uri {
    return vscode.Uri.file(path.join(fixtureRoot(), name));
}

/**
 * Poll `read` until it returns something truthy, or give up.
 *
 * Returns the value so a caller can assert on it, and throws with `what` in
 * the message on timeout -- a bare "expected true, got false" says nothing
 * about which stage of the pipeline stalled.
 */
export async function eventually<T>(
    what: string,
    read: () => T | undefined | Promise<T | undefined>,
    timeoutMs = 20_000,
    intervalMs = 250,
): Promise<T> {
    const deadline = Date.now() + timeoutMs;
    let last: T | undefined;
    for (;;) {
        last = await read();
        // Read as `unknown`: `T` may itself be null or false, which is what the
        // caller's callback signals "not yet" with.
        const seen: unknown = last;
        if (![undefined, null, false].includes(seen as undefined | null | false)) return last as T;
        if (Date.now() > deadline) {
            throw new Error(`timed out after ${timeoutMs}ms waiting for ${what}`);
        }
        await new Promise(resolve => setTimeout(resolve, intervalMs));
    }
}

/** This extension's diagnostics for a document, ignoring any other source. */
export function ourDiagnostics(uri: vscode.Uri): vscode.Diagnostic[] {
    return vscode.languages
        .getDiagnostics(uri)
        .filter(d => d.source === 'language-check');
}

/** Every inlay hint the providers offer for the whole document. */
export async function inlayHints(document: vscode.TextDocument): Promise<vscode.InlayHint[]> {
    const whole = new vscode.Range(
        new vscode.Position(0, 0),
        document.lineAt(document.lineCount - 1).range.end,
    );
    const hints = await vscode.commands.executeCommand<vscode.InlayHint[]>(
        'vscode.executeInlayHintProvider',
        document.uri,
        whole,
    );
    return hints ?? [];
}

/**
 * Every code action offered over `range`, asking again if VS Code cancels.
 *
 * A request is cancelled when the document's diagnostics change while it is
 * in flight, which a re-check landing at the same moment does. That says
 * nothing about the actions, so it is retried, not failed on.
 */
export async function codeActions(uri: vscode.Uri, range: vscode.Range): Promise<vscode.CodeAction[]> {
    return eventually('code actions that were not cancelled', async () => {
        try {
            return await vscode.commands.executeCommand<vscode.CodeAction[]>(
                'vscode.executeCodeActionProvider', uri, range) ?? [];
        } catch (err) {
            if (err instanceof Error && err.message === 'Canceled') return undefined;
            throw err;
        }
    }, 45_000);
}

/** Open a document in an editor tab, which is what the extension keys on. */
export async function openInEditor(uri: vscode.Uri): Promise<vscode.TextDocument> {
    const document = await vscode.workspace.openTextDocument(uri);
    await vscode.window.showTextDocument(document, { preview: false });
    return document;
}

/**
 * `text` with each finding id's list generation left out: `diag-7-0` reads
 * `diag-0`. The generation counts every list written since activation, so
 * it depends on what ran before; the index is what a test pins.
 */
export function withoutGeneration(text: string): string {
    return text.replace(/diag-\d+-(\d+)/gu, 'diag-$1');
}

/** Whether VS Code has reported a file of the workspace created or changed, from this call on. */
function watchFor(name: string): { reported: () => boolean; dispose: () => void } {
    const watcher = vscode.workspace.createFileSystemWatcher(new vscode.RelativePattern(fixtureRoot(), name));
    let reported = false;
    const seen = () => { reported = true; };
    watcher.onDidCreate(seen);
    watcher.onDidChange(seen);
    return { reported: () => reported, dispose: () => { watcher.dispose(); } };
}

/**
 * Do something that writes a workspace file, and wait until VS Code has
 * reported the write to extensions.
 *
 * For a test that then deletes the file: VS Code gathers events for a moment,
 * and a file created and deleted within it is never reported at all.
 */
export async function untilReported(name: string, act: () => Thenable<unknown>): Promise<void> {
    const watch = watchFor(name);
    try {
        await act();
        await eventually(`VS Code to report ${name}`, () => watch.reported() || undefined, 45_000);
    } finally {
        watch.dispose();
    }
}

/**
 * Write a workspace file from outside the editor, and wait until VS Code has
 * reported the change to extensions.
 *
 * A fixture is a folder inside this repository. Shortly after startup VS Code
 * stops watching the folder and starts watching the repository, and a change
 * made in between, about a second, is reported to nobody. The file is written
 * again until this function's own watcher hears of it, so what a test then
 * measures is the extension's answer to a change it was told of.
 */
export async function writeWatched(name: string, content: string): Promise<void> {
    const watch = watchFor(name);
    try {
        const deadline = Date.now() + 45_000;
        while (!watch.reported()) {
            assert.ok(Date.now() < deadline, `VS Code never reported a change to ${name}`);
            await vscode.workspace.fs.writeFile(fixture(name), Buffer.from(content, 'utf8'));
            // Several times the 75 ms or so over which VS Code gathers events.
            const again = Date.now() + 1_000;
            while (!watch.reported() && Date.now() < again) await new Promise(resolve => setTimeout(resolve, 25));
        }
    } finally {
        watch.dispose();
    }
}
