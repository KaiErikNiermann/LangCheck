/** The files of the workspace that can be checked, and what the config makes of them. */
import * as vscode from 'vscode';

import type { CoreService } from '../core/coreService';
import { checkableFilesGlob } from './languages';

export interface SkippedFile {
    readonly uri: vscode.Uri;
    /** The config key that turns it away: `include`, `exclude` or `file_types`. */
    readonly by: string;
    /** The config's own `exclude` pattern for it. Empty when a built-in one covers it, which always holds. */
    readonly pattern: string;
}

export interface WorkspaceFiles {
    /** What a check of the workspace checks. */
    readonly selected: readonly vscode.Uri[];
    /** What the config turns away. */
    readonly skipped: readonly SkippedFile[];
    /** Whether the core was there to say what the config selects. Without it, nothing is skipped. */
    readonly sorted: boolean;
}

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
