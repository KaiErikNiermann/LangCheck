/** Checking every file of the workspace, and going through the words that turns up. */
import * as vscode from 'vscode';

import type { SkippedFile, WorkspaceFiles } from '../checking/fileSource';
import { workspaceFiles } from '../checking/workspaceFiles';
import type { App } from '../services';
import { basename } from '../shared/paths';
import { COMMANDS, type CommandHandlers } from './ids';

/** What the workspace commands use. */
export type WorkspaceCommandDeps = Pick<App, 'checker' | 'core' | 'inspectorLog' | 'words'>;

/** A file, with the config's `exclude` pattern to set aside for it, if one covers it. */
type FileToCheck = Pick<SkippedFile, 'uri'> & Partial<Pick<SkippedFile, 'pattern'>>;

export function workspaceCommands(app: WorkspaceCommandDeps) {
    const { checker, core, inspectorLog, words } = app;

    /** Check the files that `choose` picks, one after another, until it is cancelled. */
    const checkFiles = async (title: string, choose: (files: WorkspaceFiles) => readonly FileToCheck[]): Promise<void> => {
        await vscode.window.withProgress({
            location: vscode.ProgressLocation.Notification,
            title,
            cancellable: true
        }, async (progress, token) => {
            const files = choose(await workspaceFiles(core));
            for (const { uri: file, pattern } of files) {
                if (token.isCancellationRequested) break;
                progress.report({ increment: (1 / files.length) * 100, message: vscode.l10n.t('Checking {0}', basename(file.fsPath)) });
                try {
                    const document = await vscode.workspace.openTextDocument(file);
                    await (pattern ? checker.checkExcluded(document) : checker.check(document));
                } catch (err) {
                    // VS Code opens no binary and no very large file. The rest are still checked.
                    inspectorLog.push('warn', 'checkWorkspace', `Skipped ${basename(file.fsPath)}: ${String(err)}`);
                }
            }
        });
    };

    return {
        [COMMANDS.checkWorkspace]: () => checkFiles(vscode.l10n.t('Checking workspace...'), files => files.selected.map(uri => ({ uri }))),
        /**
         * Check these files, named as `asRelativePath` does. One the config does not
         * select is left out, unless only its own `exclude` does that and is set aside.
         */
        [COMMANDS.checkFiles]: (paths: readonly string[], setExcludeAside = false) => {
            const named = new Set(paths);
            return checkFiles(vscode.l10n.t('Checking files...'), ({ selected, skipped }) => {
                const setAside = setExcludeAside ? skipped.filter(file => file.pattern !== '') : [];
                const files: FileToCheck[] = [...selected.map(uri => ({ uri })), ...setAside];
                return files.filter(({ uri }) => named.has(vscode.workspace.asRelativePath(uri)));
            });
        },
        [COMMANDS.reviewUnknownWords]: () => { words.open(); },
    } satisfies CommandHandlers;
}
