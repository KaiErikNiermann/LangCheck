/**
 * What the panels know of the workspace's files. Apart from the listing itself
 * (workspaceFiles.ts), which needs the core and Node: the browser extension
 * shares the panels and has neither.
 */
import type * as vscode from 'vscode';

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

/** The files that can be checked, and a call for each time there may be others. */
export interface WorkspaceFileSource {
    list(): Promise<WorkspaceFiles>;
    watch(changed: () => void): vscode.Disposable;
}
