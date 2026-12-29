/** Checking every file of the workspace, and going through the words that turns up. */
import * as vscode from 'vscode';

import { workspaceFiles } from '../checking/workspaceFiles';
import type { App } from '../services';
import { basename } from '../shared/paths';
import { COMMANDS, type CommandHandlers } from './ids';

/** What the workspace commands use. */
export type WorkspaceCommandDeps = Pick<App, 'checker' | 'core' | 'inspectorLog' | 'words'>;

export function workspaceCommands(app: WorkspaceCommandDeps) {
    const { checker, core, inspectorLog, words } = app;

    /** Check the files of the workspace that are `wanted`, one after another, until it is cancelled. */
    const checkFiles = async (title: string, wanted: (file: vscode.Uri) => boolean): Promise<void> => {
        await vscode.window.withProgress({
            location: vscode.ProgressLocation.Notification,
            title,
            cancellable: true
        }, async (progress, token) => {
            const files = (await workspaceFiles(core)).selected.filter(file => wanted(file));
            for (const file of files) {
                if (token.isCancellationRequested) break;
                progress.report({ increment: (1 / files.length) * 100, message: vscode.l10n.t('Checking {0}', basename(file.fsPath)) });
                try {
                    await checker.check(await vscode.workspace.openTextDocument(file));
                } catch (err) {
                    // VS Code opens no binary and no very large file. The rest are still checked.
                    inspectorLog.push('warn', 'checkWorkspace', `Skipped ${basename(file.fsPath)}: ${String(err)}`);
                }
            }
        });
    };

    return {
        [COMMANDS.checkWorkspace]: () => checkFiles(vscode.l10n.t('Checking workspace...'), () => true),
        /** Check these files, named as `asRelativePath` does. One the config does not select is left out. */
        [COMMANDS.checkFiles]: (paths: readonly string[]) => {
            const named = new Set(paths);
            return checkFiles(vscode.l10n.t('Checking files...'), file => named.has(vscode.workspace.asRelativePath(file)));
        },
        [COMMANDS.reviewUnknownWords]: () => { words.open(); },
    } satisfies CommandHandlers;
}
