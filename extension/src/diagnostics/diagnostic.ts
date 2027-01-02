/**
 * The extension's diagnostic, and the small facts about one that several
 * features need: its rule id, whether it is a spelling finding, the id the
 * webviews and hints refer to it by, and how a suggestion becomes an edit.
 */
import type * as vscode from 'vscode';

import type { ByteOffset } from '../checking/offsets';

export interface ExtendedDiagnostic extends vscode.Diagnostic {
    suggestions?: string[];
    confidence?: number;
    /** Original byte offsets from the core, needed for fingerprint matching. */
    coreStartByte?: ByteOffset;
    coreEndByte?: ByteOffset;
    /**
     * The natural language this diagnostic is about, set by the core for the
     * ones that concern a language rather than a word.
     *
     * Read from the wire rather than recovered from the message: a tag parsed
     * out of prose is exactly where a spurious install prompt would come from.
     */
    language?: string;
    /** Whether a dictionary pack for `language` can be fetched. */
    packInstallable?: boolean;
    /**
     * The category the core sorted this into, e.g. `typography.capitalization`.
     *
     * Kept because `rules:` may silence a diagnostic by its category instead
     * of by the native id on `code`, and the editor has to be able to apply
     * the same filter the core would.
     */
    unifiedId?: string;
    /** The text at the finding's range when it was checked: see {@link isStillThere}. */
    found?: string;
    /** Whether a word went on before and after that text then, as it does around a part of an identifier. */
    insideWord?: readonly [boolean, boolean];
    /**
     * The text a spelling finding is about, and the language it was checked in.
     *
     * Kept with the finding because the review of unknown words also covers
     * files a workspace check has read and VS Code has closed again.
     */
    word?: string;
    checkedAs?: string;
}

/**
 * The rule id on a diagnostic, or `fallback` when it has none.
 *
 * `code` is only ever set to a non-empty rule id string, so the fallback is
 * what callers see for a diagnostic the core gave no rule. The callers differ
 * on what that should read as (`''`, `'unknown'`, `undefined`), which is why
 * it is a parameter.
 */
export function ruleIdOf<F extends string | undefined>(diagnostic: { readonly code?: unknown }, fallback: F): string | F {
    const code = diagnostic.code;
    return typeof code === 'string' && code !== '' ? code : fallback;
}

/**
 * Whether a diagnostic says a word is misspelled.
 *
 * The category the core sorted it into decides. The rule id cannot: each
 * engine names its spelling rules its own way, and LanguageTool does so per
 * language (`MORFOLOGIK_RULE_EN_US`, `GERMAN_SPELLER_RULE`, `HUNSPELL_RULE`),
 * so guessing from it left German without "Add to dictionary". The id is read
 * only when there is no category, from a core too old to send one.
 */
export function isSpelling(diagnostic: { readonly code?: unknown; readonly unifiedId?: string }): boolean {
    if (diagnostic.unifiedId) return diagnostic.unifiedId.startsWith('spelling.');
    return /spell|morfologik/i.test(ruleIdOf(diagnostic, ''));
}

/** Whether two neighbouring characters are of one word. */
export function joinsWord(before: string | undefined, after: string | undefined): boolean {
    return /^[\p{L}\p{N}]{2}$/u.test(`${before ?? ''}${after ?? ''}`);
}

/**
 * Whether the text a finding is about is still at its range.
 *
 * A finding keeps the range it was checked at until the next check, which
 * under the onSave trigger is the next save. An edit in front of it puts
 * other text there, and a fix offered then would replace that text. An edit
 * that joins it to more of a word leaves the text and not the finding: "ee",
 * once fixed to "eek", is still at its range.
 */
export function isStillThere(document: vscode.TextDocument, { found, insideWord, range }: ExtendedDiagnostic): boolean {
    if (found === undefined) return true;
    if (document.getText(range) !== found) return false;
    if (found === '' || insideWord === undefined) return true;
    const { start, end } = range;
    const before = document.lineAt(start.line).text[start.character - 1];
    const after = document.lineAt(end.line).text[end.character];
    return (insideWord[0] || !joinsWord(before, found[0])) && (insideWord[1] || !joinsWord(found.at(-1), after));
}

export function getDiagnosticWord(document: vscode.TextDocument, diagnostic: vscode.Diagnostic): string {
    return document.getText(diagnostic.range);
}

/**
 * Whether a diagnostic is a spelling finding on exactly `word`, case and all.
 *
 * Case-sensitive on purpose: this is what "fix all" matches on, and it must not
 * rewrite a capitalised occurrence with a lowercase replacement. The dictionary
 * paths compare lowercased words and do not use this.
 */
export function isSpellingOf(document: vscode.TextDocument, diagnostic: ExtendedDiagnostic, word: string): boolean {
    return isSpelling(diagnostic) && getDiagnosticWord(document, diagnostic) === word;
}

declare const diagIdBrand: unique symbol;

/**
 * The id a hint, a code action or a webview uses for one diagnostic: which
 * of the document's lists it came from (the store's generation) and its
 * position in that list, as `diag-G-N`.
 *
 * The generation is what makes an id safe to act on later: a list is
 * replaced when a check finds something else and on every removal, and position N of
 * the new list is a different finding. An id from an older list resolves to
 * nothing (DiagnosticStore.resolve) instead of to whatever moved into its
 * place.
 *
 * Only {@link diagId} makes one. Every id the extension receives back (a
 * command argument, a webview message) is one it handed out, and typing it so
 * keeps an unrelated string, say a rule id, from being passed where an index
 * is meant.
 */
export type DiagId = string & { readonly [diagIdBrand]: true };

/** The id for the diagnostic at `index` of the list of `generation`. */
export function diagId(generation: number, index: number): DiagId {
    return `diag-${generation}-${index}` as DiagId;
}

/** The generation and index back out of a {@link diagId}, or `undefined` for anything else. */
export function parseDiagId(id: string): { readonly generation: number; readonly index: number } | undefined {
    const match = /^diag-(\d{1,15})-(\d{1,15})$/u.exec(id);
    return match === null ? undefined : { generation: Number(match[1]), index: Number(match[2]) };
}

/**
 * The text an `Insert "x"` suggestion inserts, or `null` for any other one.
 *
 * LanguageTool words some fixes as an instruction rather than a replacement,
 * and replacing the flagged range with the literal instruction text would be
 * wrong.
 */
export function insertedText(suggestion: string): string | null {
    const insertMatch = /^Insert\s+["\u201C](.+)["\u201D]$/.exec(suggestion);
    return insertMatch && insertMatch[1] ? insertMatch[1] : null;
}

/**
 * Add a suggestion to `edit`: an insertion at the end of the range for an
 * `Insert "x"` suggestion, otherwise a replacement of the range (an empty
 * suggestion deletes it).
 */
export function addSuggestionEdit(edit: vscode.WorkspaceEdit, uri: vscode.Uri, range: vscode.Range, suggestion: string): void {
    const inserted = insertedText(suggestion);
    if (inserted !== null) {
        edit.insert(uri, range.end, inserted);
    } else {
        edit.replace(uri, range, suggestion);
    }
}

/**
 * The core's `ignore` request for one diagnostic.
 *
 * It carries the full text and the original byte offsets, because the ignore
 * store keys on the fingerprint the core made when it reported the finding.
 */
export function ignoreRequest(diagnostic: ExtendedDiagnostic, document: vscode.TextDocument, text: string) {
    return {
        ignore: {
            message: diagnostic.message,
            context: document.getText(diagnostic.range),
            text,
            startByte: diagnostic.coreStartByte ?? 0,
            endByte: diagnostic.coreEndByte ?? 0,
        },
    };
}
