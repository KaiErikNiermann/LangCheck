/**
 * The unknown-words panel: every word no dictionary knows, over the documents
 * checked so far, to go through in one pass.
 */
import * as vscode from 'vscode';

import { COMMANDS, executeCommand } from '../../commands/ids';
import { parseFileScope } from '../../config/parsing';
import type { AddedWords } from '../../diagnostics/dictionary';
import type { DiagnosticStore } from '../../diagnostics/store';
import { unknownWords, type UnknownWord } from '../../diagnostics/unknownWords';
import { createBesidePanel, webviewHtml } from './html';
import type { ExtensionToWordsMessage, WordRow, WordsLabels, WordsToExtensionMessage } from './wordsProtocol';

export interface WordsDeps {
    readonly context: vscode.ExtensionContext;
    readonly store: DiagnosticStore;
    /** The config's text, `''` without one. */
    readonly configText: () => string;
    readonly addWords: (words: readonly string[]) => Promise<AddedWords>;
}

/** How long a run of finished checks is gathered into one update of the list. */
const UPDATE_DELAY_MS = 100;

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
        checkOnly: vscode.l10n.t('Only check these files'),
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

function toRow(word: UnknownWord): WordRow {
    return {
        key: word.key,
        word: word.word,
        count: word.uses.length,
        files: word.uris.map(uri => vscode.workspace.asRelativePath(vscode.Uri.parse(uri))),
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
        this.panel.onDidDispose(() => {
            clearTimeout(this.pending);
            this.pending = undefined;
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

    private post(message: ExtensionToWordsMessage): void {
        void this.panel?.webview.postMessage(message);
    }

    private sendWords(): void {
        const documents = [...this.deps.store];
        this.post({
            type: 'setWords',
            payload: {
                words: unknownWords(documents).map(word => toRow(word)),
                documents: documents.length,
                scope: parseFileScope(this.deps.configText()),
            },
        });
    }

    private async checkWorkspace(): Promise<void> {
        this.post({ type: 'setChecking', payload: true });
        try {
            await executeCommand(COMMANDS.checkWorkspace);
        } finally {
            this.post({ type: 'setChecking', payload: false });
        }
    }

    private async receive(message: WordsToExtensionMessage): Promise<void> {
        switch (message.type) {
            case 'ready':
                this.post({ type: 'setLabels', payload: labels() });
                this.sendWords();
                break;
            case 'checkWorkspace':
                await this.checkWorkspace();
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
