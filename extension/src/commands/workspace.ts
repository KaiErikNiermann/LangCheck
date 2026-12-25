/** Checking every file of the workspace, and going through the words that turns up. */
import * as vscode from 'vscode';

import { checkableFilesGlob } from '../checking/languages';
import type { App } from '../services';
import { basename } from '../shared/paths';
import { COMMANDS, type CommandHandlers } from './ids';

/** What the workspace commands use. */
export type WorkspaceCommandDeps = Pick<App, 'checker' | 'core' | 'inspectorLog' | 'words'>;

export function workspaceCommands(app: WorkspaceCommandDeps) {
    const { checker, core, inspectorLog, words } = app;

    /** Every file there is a grammar or a schema for, less those the config turns away. */
    const filesToCheck = async (): Promise<vscode.Uri[]> => {
        const files = await vscode.workspace.findFiles(checkableFilesGlob(core.schemaExtensions));
        const root = vscode.workspace.workspaceFolders?.[0]?.uri;
        const skipped = root && (await core.listConfigFiles())?.skipped;
        if (!skipped) return files;
        const turnedAway = new Set(skipped.map(file => vscode.Uri.joinPath(root, file.path ?? '').toString()));
        return files.filter(file => !turnedAway.has(file.toString()));
    };

    return {
        [COMMANDS.checkWorkspace]: async () => {
            await vscode.window.withProgress({
                location: vscode.ProgressLocation.Notification,
                title: vscode.l10n.t('Checking workspace...'),
                cancellable: true
            }, async (progress, token) => {
                const files = await filesToCheck();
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
        },
        [COMMANDS.reviewUnknownWords]: () => { words.open(); },
    } satisfies CommandHandlers;
}
