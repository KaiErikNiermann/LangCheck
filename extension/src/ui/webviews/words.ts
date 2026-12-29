/**
 * The unknown-words panel: every word no dictionary knows, over the documents
 * checked so far, to go through in one pass.
 */
import * as vscode from 'vscode';

import type { WorkspaceFiles } from '../../checking/workspaceFiles';
import { COMMANDS, executeCommand } from '../../commands/ids';
import { filePattern } from '../../config/filePatterns';
import { parseFileScope } from '../../config/parsing';
import type { AddedWords } from '../../diagnostics/dictionary';
import type { DiagnosticStore } from '../../diagnostics/store';
import { unknownWords, type UnknownWord } from '../../diagnostics/unknownWords';
import { createBesidePanel, webviewHtml } from './html';
import type { ExtensionToWordsMessage, FileCheck, WordRow, WordsCheck, WordsFiles, WordsLabels, WordsToExtensionMessage } from './wordsProtocol';

export interface WordsDeps {
    readonly context: vscode.ExtensionContext;
    readonly store: DiagnosticStore;
    /** The config's text, `''` without one. */
    readonly configText: () => string;
    /** The files that can be checked, and a call for each time there may be others. */
    readonly files: {
        list(): Promise<WorkspaceFiles>;
        watch(changed: () => void): vscode.Disposable;
    };
    readonly addWords: (words: readonly string[]) => Promise<AddedWords>;
}

/** How long a run of finished checks is gathered into one update of the list. */
const UPDATE_DELAY_MS = 100;
/** The same for files that come and go. Listing them walks the workspace. */
const FILES_DELAY_MS = 500;

function labels(): WordsLabels {
    return {
        title: vscode.l10n.t('Unknown words'),
        search: vscode.l10n.t('Filter the words'),
        placeholder: vscode.l10n.t('Filter, e.g. {0}', 'count:>=3 -file:drafts'),
        checkWorkspace: vscode.l10n.t('Check whole workspace'),
        checking: vscode.l10n.t('Checking workspace...'),
        // The panel fills these in, so their placeholders stay.
        shown: vscode.l10n.t('Words: {0} of {1}'),
        real: vscode.l10n.t('Probably real words'),
        typos: vscode.l10n.t('Possible typos'),
        typosHint: vscode.l10n.t('Rare, and close to a known word'),
        tickShown: vscode.l10n.t('Tick all shown: {0}'),
        tick: vscode.l10n.t('Tick "{0}"'),
        tickRange: vscode.l10n.t('Shift+click ticks everything from the last one to here'),
        goTo: vscode.l10n.t('Go to use {0} of {1}'),
        suggestion: vscode.l10n.t('Suggestion: {0}'),
        moreFiles: vscode.l10n.t('and {0} more'),
        none: vscode.l10n.t('No unknown words in the documents checked so far.'),
        noMatch: vscode.l10n.t('No word matches the filter.'),
        badPattern: vscode.l10n.t('this file pattern cannot be read'),
        filesMatching: vscode.l10n.t('Files matching: {0}, not checked yet: {1}'),
        filesLeftOut: vscode.l10n.t('Files matching: {0}, all left out by the config: {1}'),
        filesNone: vscode.l10n.t('No file that can be checked matches this filter.'),
        checkFiles: vscode.l10n.t('Check files: {0}'),
        checkOnly: vscode.l10n.t('Only check these files'),
        choose: vscode.l10n.t('Choose files...'),
        chooseTitle: vscode.l10n.t('Choose files to check'),
        filterFiles: vscode.l10n.t('Filter the files'),
        allFiles: vscode.l10n.t('All files'),
        useExclude: vscode.l10n.t("Use the config's exclude (files: {0})"),
        saveExclude: vscode.l10n.t('Save to config: files left out are then never checked, also not in the editor'),
        addsToExclude: vscode.l10n.t('Added to exclude: {0}'),
        alwaysLeftOut: vscode.l10n.t('Always left out, such as those in node_modules: {0}'),
        manyFiles: vscode.l10n.t('This checks {0} files. The config excludes {1} of them.'),
        staysExcluded: vscode.l10n.t('The config still excludes files you ticked, so later checks leave them out again: {0}'),
        cancel: vscode.l10n.t('Cancel'),
        checkOnlyHint: vscode.l10n.t('Filter by file first, e.g. {0}', 'file:docs/**'),
        onlyChecked: vscode.l10n.t('Only checked: {0}'),
        notChecked: vscode.l10n.t('Not checked: {0}'),
        editConfig: vscode.l10n.t('Edit config'),
        add: vscode.l10n.t('Add to dictionary: {0}'),
        adding: vscode.l10n.t('Adding to dictionary...'),
        hidden: vscode.l10n.t('Hidden by the filter: {0}'),
        refused: vscode.l10n.t('Not added: {0}'),
    };
}

const relative = (uri: vscode.Uri): string => vscode.workspace.asRelativePath(uri);

function toRow(word: UnknownWord): WordRow {
    return {
        key: word.key,
        word: word.word,
        count: word.uses.length,
        files: word.uris.map(uri => relative(vscode.Uri.parse(uri))),
        languages: [...word.languages],
        suggestion: word.suggestion ?? '',
        typo: word.likelyTypo,
    };
}

/**
 * Where `key` is in `document`: at `range`, or, when the text has changed
 * since the check, at the use nearest to it.
 */
export function locate(document: vscode.TextDocument, range: vscode.Range, key: string): vscode.Range | undefined {
    if (document.getText(range).toLowerCase() === key) return range;
    const expected = document.offsetAt(range.start);
    const text = document.getText().toLowerCase();
    let nearest: number | undefined;
    for (let at = text.indexOf(key); at !== -1; at = text.indexOf(key, at + key.length)) {
        if (nearest === undefined || Math.abs(at - expected) < Math.abs(nearest - expected)) nearest = at;
    }
    return nearest === undefined
        ? undefined
        : new vscode.Range(document.positionAt(nearest), document.positionAt(nearest + key.length));
}

export class WordsPanel {
    private panel: vscode.WebviewPanel | null = null;
    private listeners: vscode.Disposable[] = [];
    private pending: ReturnType<typeof setTimeout> | undefined;
    private pendingFiles: ReturnType<typeof setTimeout> | undefined;
    /** Counts the listings, so that a slow one does not replace a later one. */
    private listing = 0;

    constructor(private readonly deps: WordsDeps) {}

    /** Show the panel, creating it on first use. */
    open(): void {
        if (this.panel) {
            this.panel.reveal();
            return;
        }
        const { extensionPath } = this.deps.context;
        const title = labels().title;
        this.panel = createBesidePanel(extensionPath, 'unknownWords', title, ['dist']);
        this.panel.webview.html = webviewHtml(this.panel.webview, extensionPath, { script: 'words', title });
        this.listeners.push(this.panel.webview.onDidReceiveMessage(
            (message: WordsToExtensionMessage) => this.receive(message)));
        this.listeners.push(this.deps.files.watch(() => this.updateFiles()));
        this.panel.onDidDispose(() => {
            clearTimeout(this.pending);
            clearTimeout(this.pendingFiles);
            this.pending = undefined;
            this.pendingFiles = undefined;
            this.panel = null;
            for (const listener of this.listeners) listener.dispose();
            this.listeners = [];
        });
    }

    /** Take up what the store holds now, soon: a workspace check lands many documents in a row. */
    update(): void {
        if (!this.panel || this.pending !== undefined) return;
        this.pending = setTimeout(() => {
            this.pending = undefined;
            this.sendWords();
        }, UPDATE_DELAY_MS);
    }

    /** List the files again, soon: some came or went, or the config selects others. */
    updateFiles(): void {
        if (!this.panel || this.pendingFiles !== undefined) return;
        this.pendingFiles = setTimeout(() => {
            this.pendingFiles = undefined;
            void this.sendFiles();
        }, FILES_DELAY_MS);
    }

    private post(message: ExtensionToWordsMessage): void {
        void this.panel?.webview.postMessage(message);
    }

    private sendWords(): void {
        const documents = [...this.deps.store];
        this.post({
            type: 'setWords',
            payload: {
                words: unknownWords(documents).map(word => toRow(word)),
                checked: documents.map(([uri]) => relative(vscode.Uri.parse(uri))),
                scope: parseFileScope(this.deps.configText()),
            },
        });
    }

    private async sendFiles(): Promise<void> {
        const listing = ++this.listing;
        let payload: WordsFiles | null = null;
        try {
            const files = await this.deps.files.list();
            if (files.sorted) {
                payload = {
                    selected: files.selected.map(uri => relative(uri)),
                    skipped: files.skipped.map(({ uri, by, pattern }) => ({ path: relative(uri), by, pattern })),
                };
            }
        } catch {
            // The core went away. Its successor has the files listed again.
        }
        if (listing === this.listing) this.post({ type: 'setFiles', payload });
    }

    private async check(what: WordsCheck, run: () => Thenable<unknown>): Promise<void> {
        this.post({ type: 'setChecking', payload: what });
        try {
            await run();
        } finally {
            this.post({ type: 'setChecking', payload: null });
        }
    }

    private checkWorkspace(): Promise<void> {
        return this.check('workspace', () => executeCommand(COMMANDS.checkWorkspace));
    }

    private async checkFiles({ paths, exclude, setExcludeAside }: FileCheck): Promise<void> {
        await this.check('files', async () => {
            const wanted = new Set(paths);
            if (exclude.length > 0) {
                // The reload drops the words of files that are not open. Those checked
                // before are checked again, less the ones that are excluded with this.
                const matchers = exclude.map(pattern => filePattern(pattern));
                for (const [uri] of this.deps.store) {
                    const file = relative(vscode.Uri.parse(uri));
                    if (!matchers.some(matches => matches?.(file))) wanted.add(file);
                }
                if (!await executeCommand<boolean>(COMMANDS.excludeFiles, exclude)) return;
            }
            await executeCommand(COMMANDS.checkFiles, [...wanted], setExcludeAside);
        });
    }

    private async receive(message: WordsToExtensionMessage): Promise<void> {
        switch (message.type) {
            case 'ready':
                this.post({ type: 'setLabels', payload: labels() });
                this.sendWords();
                await this.sendFiles();
                break;
            case 'checkWorkspace':
                await this.checkWorkspace();
                break;
            case 'checkFiles':
                await this.checkFiles(message.payload);
                break;
            case 'checkOnly':
                // The reload dropped the words of the files that are not open.
                if (await executeCommand<boolean>(COMMANDS.checkOnly, message.payload)) await this.checkWorkspace();
                break;
            case 'editConfig':
                // Beside the panel, not over it.
                await vscode.commands.executeCommand('workbench.action.focusFirstEditorGroup');
                await executeCommand(COMMANDS.editConfig);
                break;
            case 'addWords': {
                const { added, refused } = await this.deps.addWords(message.payload);
                // The list without them first: a word leaves it and its tick in one go.
                this.sendWords();
                this.post({ type: 'wordsAdded', payload: { added, refused } });
                break;
            }
            case 'goToUse':
                await this.goToUse(message.payload.key, message.payload.use);
                break;
        }
    }

    /** Show a use beside the panel, which keeps the keyboard, as VS Code's own search results do. */
    private async goToUse(key: string, use: number): Promise<void> {
        const found = unknownWords(this.deps.store).find(w => w.key === key)?.uses[use];
        if (!found) return;
        const document = await vscode.workspace.openTextDocument(vscode.Uri.parse(found.uri));
        const range = locate(document, found.range, key);
        await vscode.window.showTextDocument(document, {
            viewColumn: vscode.ViewColumn.One,
            preserveFocus: true,
            preview: true,
            ...(range && { selection: range }),
        });
    }
}
