/**
 * Inlay hints in the word lists: some of the forms a line brings.
 *
 * `Zorbhaus/Haus; Zorbhäusern, …` shows what the model word does. Off unless
 * `languageCheck.wordLists.showForms` is on; the forms come from the core, which
 * answers for the lines in view alone, and nothing is written to the file.
 */
import * as vscode from 'vscode';

import { isWordList } from '../config/wordlist';
import type { WorkspaceConfigState } from '../config/state';
import { getSetting, settingId } from '../config/settings';
import type { CoreService } from '../core/coreService';
import { uriKey, type UriKey } from '../shared/documents';
import type { Logger } from '../shared/logger';
import type { InlayHintSwitch } from './inlayHints';

/** The bounds of `wordLists.maxForms` in package.json, held for a value typed past them. */
const FEWEST_FORMS = 1;
const MOST_FORMS = 10;

interface LineForms {
    readonly forms: readonly string[];
    readonly more: boolean;
}

export interface WordFormHintDeps {
    readonly core: CoreService;
    readonly configState: WorkspaceConfigState;
    readonly log: Logger;
    /** Fired when the findings, the config or the dictionary changed. */
    readonly emitter: vscode.EventEmitter<void>;
    readonly hintSwitch: InlayHintSwitch;
}

function bound(value: number): number {
    return Number.isFinite(value) ? Math.min(MOST_FORMS, Math.max(FEWEST_FORMS, Math.trunc(value))) : FEWEST_FORMS;
}

/** The lines of `range` that could bring a form: not blank, a comment or `*`. */
function wordLines(document: vscode.TextDocument, range: vscode.Range): vscode.TextLine[] {
    const lines: vscode.TextLine[] = [];
    for (let n = range.start.line; n <= Math.min(range.end.line, document.lineCount - 1); n++) {
        const line = document.lineAt(n);
        const text = line.text.trim();
        if (text !== '' && !text.startsWith('#') && !text.startsWith('*')) lines.push(line);
    }
    return lines;
}

function hintAfter(line: vscode.TextLine, { forms, more }: LineForms): vscode.InlayHint {
    const position = new vscode.Position(line.lineNumber, line.text.trimEnd().length);
    const hint = new vscode.InlayHint(position, `; ${forms.join(', ')}${more ? ', …' : ''}`);
    hint.tooltip = vscode.l10n.t('Some of the forms this line brings. Nothing is written to the file.');
    return hint;
}

export function registerWordFormHints(subscriptions: vscode.Disposable[], deps: WordFormHintDeps): void {
    const { core, configState, log, emitter, hintSwitch } = deps;
    // By the line as written, which its forms depend on beside the dictionary.
    // Emptied whenever that may have changed.
    const known = new Map<UriKey, Map<string, LineForms>>();

    async function hints(document: vscode.TextDocument, range: vscode.Range): Promise<vscode.InlayHint[]> {
        if (!getSetting('wordLists.showForms') || !hintSwitch.enabled) return [];
        if (!isWordList(document.uri, configState)) return [];
        const client = core.ready();
        if (!client) return [];

        const lines = wordLines(document, range);
        const key = uriKey(document.uri);
        const cached = known.get(key) ?? new Map<string, LineForms>();
        known.set(key, cached);
        const missing = [...new Set(lines.map(line => line.text))].filter(text => !cached.has(text));
        if (missing.length > 0) {
            const response = await client.sendRequest({
                wordForms: {
                    filePath: document.uri.fsPath,
                    lines: missing,
                    maxForms: bound(getSetting('wordLists.maxForms')),
                },
            });
            const answered = response.wordForms?.lines ?? [];
            for (const [index, text] of missing.entries()) {
                const answer = answered[index];
                if (answer) cached.set(text, { forms: answer.forms ?? [], more: answer.more ?? false });
            }
        }
        return lines.flatMap(line => {
            const found = cached.get(line.text);
            return found && found.forms.length > 0 ? [hintAfter(line, found)] : [];
        });
    }

    subscriptions.push(
        emitter.event(() => known.clear()),
        vscode.workspace.onDidCloseTextDocument(document => known.delete(uriKey(document.uri))),
        vscode.workspace.onDidChangeConfiguration(event => {
            if (event.affectsConfiguration(settingId('wordLists.showForms')) || event.affectsConfiguration(settingId('wordLists.maxForms'))) {
                emitter.fire();
            }
        }),
        vscode.languages.registerInlayHintsProvider({ scheme: 'file' }, {
            onDidChangeInlayHints: emitter.event,
            provideInlayHints: (document, range) => hints(document, range).catch((error: unknown) => {
                log.warn('Could not list the forms of a word list', { err: String(error) });
                return [];
            }),
        }),
    );
}
