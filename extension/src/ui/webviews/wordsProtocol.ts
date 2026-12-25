/**
 * What the unknown-words panel and the extension say to each other.
 *
 * On its own, without imports, so the panel's own build can read the types.
 */

/** A word as the panel lists it. */
export interface WordRow {
    /** What the word is known by: itself, in lower case. */
    key: string;
    word: string;
    count: number;
    /** The files it is in, relative to the workspace. */
    files: string[];
    languages: string[];
    suggestion: string;
    /** Probably a slip. It sorts the word and never hides it. */
    typo: boolean;
}

/** The panel's text, in the language VS Code runs in. `{0}` and `{1}` are filled in by the panel. */
export interface WordsLabels {
    title: string;
    search: string;
    placeholder: string;
    checkWorkspace: string;
    checking: string;
    shown: string;
    real: string;
    typos: string;
    typosHint: string;
    tickShown: string;
    tick: string;
    tickRange: string;
    goTo: string;
    suggestion: string;
    moreFiles: string;
    none: string;
    noMatch: string;
}

export interface WordsState {
    words: WordRow[];
    /** How many documents have been checked. */
    documents: number;
}

export type ExtensionToWordsMessage =
    | { type: 'setLabels'; payload: WordsLabels }
    | { type: 'setWords'; payload: WordsState }
    | { type: 'setChecking'; payload: boolean };

export type WordsToExtensionMessage =
    | { type: 'ready' }
    | { type: 'checkWorkspace' }
    /** Go to one use of a word, the first being 0. */
    | { type: 'goToUse'; payload: { key: string; use: number } };
