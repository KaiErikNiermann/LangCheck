/** Dropping what was found in a document that is not there any more. */
import * as vscode from 'vscode';

import type { DiagnosticStore } from '../diagnostics/store';
import { uriKey } from '../shared/documents';
import type { CheckResults } from './results';
import { isNotFound } from '../config/file';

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
        return isNotFound(err);
    }
}

/**
 * Take the findings of a deleted file out of the Problems panel, a renamed
 * one's under its old name too. A file still shown in a tab keeps them until
 * that is closed: its text is there to be read, and to be saved again. Those
 * of an untitled document go when it is closed.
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
        // By its tab, not by its document: a change of language closes and opens
        // that as well, and it is reported closed before its tab is.
        vscode.window.tabGroups.onDidChangeTabs(({ closed }) => {
            drop(closed.flatMap(({ input }) => input instanceof vscode.TabInputText && input.uri.scheme === 'untitled' ? [input.uri] : [])
                .filter(uri => store.has(uriKey(uri)) && !inATab(uriKey(uri))));
        }),
    );
}
