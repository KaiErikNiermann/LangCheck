/**
 * Finding, reading and writing the workspace's `.languagecheck` config file.
 *
 * There are two ways of finding it, and they differ on purpose:
 * - A command that edits the config takes the first name that exists and
 *   falls back to creating `.languagecheck.yaml`, so there is always a file to
 *   write to ({@link resolveConfigForEdit}).
 * - A reader that only looks takes the first name that actually reads, and
 *   gets nothing when none does ({@link readFirstConfig}).
 */
import * as vscode from 'vscode';

import { errorMessage } from '../shared/errors';

/**
 * Config files are UTF-8. Decoded as Buffer#toString did: a malformed
 * sequence becomes U+FFFD and a leading byte-order mark is kept (TextDecoder
 * strips it unless told not to, and a rewrite would then drop it). Unlike
 * Buffer, this also runs in a browser.
 */
const UTF8 = new TextDecoder('utf-8', { ignoreBOM: true });

/**
 * What a config created by "Edit Config" starts as: what having no file
 * meant (Harper on, every other engine off), and where every key is listed.
 */
export const NEW_CONFIG_TEXT = `# LangCheck config. Every key is described in
# https://github.com/KaiErikNiermann/LangCheck/blob/main/docs/guide/configuration.md
engines:
  harper: true
`;

/** Every name the core accepts for the config, in the order it looks. */
export const CONFIG_FILE_NAMES = ['.languagecheck.yaml', '.languagecheck.yml', '.languagecheck.json'] as const;

/** The first of {@link CONFIG_FILE_NAMES} that exists in `folder`. */
async function existingConfig(folder: vscode.WorkspaceFolder): Promise<vscode.Uri | undefined> {
    for (const name of CONFIG_FILE_NAMES) {
        const uri = vscode.Uri.joinPath(folder.uri, name);
        try {
            await vscode.workspace.fs.stat(uri);
            return uri;
        } catch { /* not found */ }
    }
    return undefined;
}

/** The file a command should edit: the first config that exists, else a new `.languagecheck.yaml`. */
export async function resolveConfigForEdit(folder: vscode.WorkspaceFolder): Promise<vscode.Uri> {
    return await existingConfig(folder) ?? vscode.Uri.joinPath(folder.uri, '.languagecheck.yaml');
}

/** Whether a file operation failed because there is no such file. */
export function isNotFound(thrown: unknown): boolean {
    return thrown instanceof Error && 'code' in thrown && thrown.code === 'FileNotFound';
}

/**
 * The config's text for a command to edit: `''` when there is no file yet.
 *
 * Any other failure is thrown: an edit of `''` would replace a config that is
 * there and only could not be read just now.
 */
export async function readConfigToEdit(uri: vscode.Uri): Promise<string> {
    try {
        return UTF8.decode(await vscode.workspace.fs.readFile(uri));
    } catch (err) {
        if (isNotFound(err)) return '';
        throw err;
    }
}

/**
 * A word list's text, or `''` when it cannot be read: a missing one simply
 * holds no words. A config to be written back is {@link readConfigToEdit}'s.
 */
export async function readTextOrEmpty(uri: vscode.Uri): Promise<string> {
    try {
        return UTF8.decode(await vscode.workspace.fs.readFile(uri));
    } catch {
        return '';
    }
}

export async function writeConfigText(uri: vscode.Uri, content: string): Promise<void> {
    await vscode.workspace.fs.writeFile(uri, new TextEncoder().encode(content));
}

/** The first config that reads, for callers that only look at it. */
export async function readFirstConfig(
    folder: vscode.WorkspaceFolder,
): Promise<{ uri: vscode.Uri; text: string } | undefined> {
    for (const name of CONFIG_FILE_NAMES) {
        const uri = vscode.Uri.joinPath(folder.uri, name);
        try {
            return { uri, text: UTF8.decode(await vscode.workspace.fs.readFile(uri)) };
        } catch { /* not found, try next */ }
    }
    return undefined;
}

/** The folder whose config a command edits, with a warning when no folder is open. */
export function workspaceFolderOrWarn(): vscode.WorkspaceFolder | undefined {
    const folder = vscode.workspace.workspaceFolders?.[0];
    if (!folder) {
        vscode.window.showWarningMessage(vscode.l10n.t('No workspace folder open.'));
    }
    return folder;
}

export function showConfigUpdateError(err: unknown): void {
    vscode.window.showErrorMessage(vscode.l10n.t('Failed to update config: {0}', errorMessage(err)));
}

/**
 * The config the core reads for this workspace: the first of
 * {@link CONFIG_FILE_NAMES} that exists at the root of the first workspace
 * folder. `undefined` when there is no folder, or no config there yet.
 *
 * See "Where the config is read from" in docs/guide/configuration.md.
 */
export async function configInEffect(): Promise<vscode.Uri | undefined> {
    const folder = vscode.workspace.workspaceFolders?.[0];
    return folder && existingConfig(folder);
}
