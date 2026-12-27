/** Which files are wordlists, and reading one somebody may be writing at that moment. */
import * as path from 'path';
import * as vscode from 'vscode';

import { parseDictionaryPaths, wordsAdded } from './parsing';
import { getSetting } from './settings';
import type { WorkspaceConfigState } from './state';

/**
 * The wordlists with a fixed place: the one `Add to dictionary` writes to, and
 * those the settings and the config name, as written (relative to the workspace).
 */
export function namedWordlists(configState: WorkspaceConfigState): Set<string> {
    const paths = new Set<string>(['.languagecheck/dictionary.txt', ...getSetting('dictionaries.paths')]);
    if (configState.seen.state === 'present') {
        for (const configured of parseDictionaryPaths(configState.seen.text)) paths.add(configured);
    }
    return paths;
}

/** Whether the core reads `uri` as a wordlist of the first workspace folder. */
export function isWordList(uri: vscode.Uri, configState: WorkspaceConfigState): boolean {
    const folder = vscode.workspace.workspaceFolders?.[0];
    if (!folder) return false;
    const relative = path.relative(folder.uri.fsPath, uri.fsPath).split(path.sep).join('/');
    if (/^\.languagecheck\/dictionary\.[^/]+\.txt$/u.test(relative)) return true;
    return [...namedWordlists(configState)].some(named => path.resolve(folder.uri.fsPath, named) === uri.fsPath);
}

/** Longer than a program takes between emptying a small file and writing it. */
export const REWRITE_MS = 250;

/**
 * A changed wordlist's text, given what it held `before`.
 *
 * Most programs save a file by emptying it and then writing it, and a change
 * event can be answered in between. The list then seems to have lost its words,
 * and losing one makes every finding go and come back. So a list with words
 * missing is read once more, a moment later.
 */
export async function readChangedWordlist(
    read: () => Promise<string>,
    before: () => string,
): Promise<string> {
    const text = await read();
    if (wordsAdded(before(), text) !== null) return text;
    await new Promise(resolve => { setTimeout(resolve, REWRITE_MS); });
    return read();
}
