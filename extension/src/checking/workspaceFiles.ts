/** The files of the workspace that can be checked, and what the config makes of them. */
import * as vscode from 'vscode';

import type { CoreService } from '../core/coreService';
import type { SkippedFile, WorkspaceFiles } from './fileSource';
import { checkableFilesGlob } from './languages';

/** Every file there is a grammar or a schema for, sorted by whether the config selects it. */
export async function workspaceFiles(core: Pick<CoreService, 'schemaExtensions' | 'listConfigFiles'>): Promise<WorkspaceFiles> {
    const files = await vscode.workspace.findFiles(checkableFilesGlob(core.schemaExtensions));
    const root = vscode.workspace.workspaceFolders?.[0]?.uri;
    const listing = root && await core.listConfigFiles();
    if (!listing) return { selected: files, skipped: [], sorted: false };
    const turnedAway = new Map((listing.skipped ?? []).map(file =>
        [vscode.Uri.joinPath(root, file.path ?? '').toString(), { by: file.rejectedBy ?? '', pattern: file.excludePattern ?? '' }]));
    const selected: vscode.Uri[] = [];
    const skipped: SkippedFile[] = [];
    for (const uri of files) {
        const reason = turnedAway.get(uri.toString());
        if (reason) skipped.push({ uri, ...reason });
        else selected.push(uri);
    }
    return { selected, skipped, sorted: true };
}

/** Folders whose files come and go without being any that are checked. */
const BUSY_FOLDER = /\/(?:\.git|\.languagecheck|node_modules)\//;

/** Calls `changed` when a file or folder appears or goes. */
export function watchWorkspaceFiles(changed: () => void): vscode.Disposable {
    // Of every name: a folder that goes is one event, without its files.
    const watcher = vscode.workspace.createFileSystemWatcher('**/*', false, true, false);
    const tell = (uri: vscode.Uri) => { if (!BUSY_FOLDER.test(uri.path)) changed(); };
    watcher.onDidCreate(tell);
    watcher.onDidDelete(tell);
    return watcher;
}
