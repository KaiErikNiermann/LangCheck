/** Dropping what was found in a file that is not there any more. */
import * as vscode from 'vscode';

import type { DiagnosticStore } from '../diagnostics/store';
import { uriKey } from '../shared/documents';
import type { CheckResults } from './results';

interface DeletedFileDeps {
    readonly results: CheckResults;
    readonly store: DiagnosticStore;
}

/** Whether a tab shows the document of `key`. A document can be open without one, after a workspace check. */
function inATab(key: string): boolean {
    return vscode.window.tabGroups.all.some(group => group.tabs.some(
        ({ input }) => input instanceof vscode.TabInputText && uriKey(input.uri) === key));
}

async function isGone(uri: vscode.Uri): Promise<boolean> {
    try {
        await vscode.workspace.fs.stat(uri);
        return false;
    } catch (err) {
        return err instanceof vscode.FileSystemError && err.code === 'FileNotFound';
    }
}

/**
 * Take the findings of a deleted file out of the Problems panel, a renamed
 * one's under its old name too. A file still shown in a tab keeps them until
 * that is closed: its text is there to be read, and to be saved again.
 */
export function registerDeletedFiles(subscriptions: vscode.Disposable[], { results, store }: DeletedFileDeps): void {
    const drop = (uris: vscode.Uri[]) => {
        if (uris.length === 0) return;
        for (const uri of uris) {
            results.forget(uriKey(uri));
            store.forget(uriKey(uri), uri);
        }
        store.notify();
    };
    const files = vscode.workspace.createFileSystemWatcher('**/*', true, true, false);
    subscriptions.push(
        files,
        files.onDidDelete(deleted => { drop(store.urisAt(deleted).filter(uri => !inATab(uriKey(uri)))); }),
        vscode.workspace.onDidCloseTextDocument(async ({ uri }) => {
            if (uri.scheme === 'file' && store.has(uriKey(uri)) && await isGone(uri)) drop([uri]);
        }),
    );
}
