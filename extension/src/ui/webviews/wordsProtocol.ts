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
    badPattern: string;
    filesMatching: string;
    filesLeftOut: string;
    filesNone: string;
    checkFiles: string;
    checkOnly: string;
    choose: string;
    chooseTitle: string;
    filterFiles: string;
    allFiles: string;
    useExclude: string;
    saveExclude: string;
    addsToExclude: string;
    alwaysLeftOut: string;
    manyFiles: string;
    staysExcluded: string;
    cancel: string;
    checkOnlyHint: string;
    onlyChecked: string;
    notChecked: string;
    editConfig: string;
    add: string;
    adding: string;
    hidden: string;
    refused: string;
}

export interface WordsState {
    words: WordRow[];
    /** The files checked so far, relative to the workspace. */
    checked: string[];
    /** What `include` and `exclude` list in the config. */
    scope: { include: readonly string[]; exclude: readonly string[] };
}

/** The files that can be checked, relative to the workspace, by whether the config selects them. */
export interface WordsFiles {
    selected: string[];
    /** Each with the config key that leaves it out, and the config's own `exclude` pattern that does, if one does. */
    skipped: { path: string; by: string; pattern: string }[];
}

/** A check the panel started, by the button it is from. */
export type WordsCheck = 'workspace' | 'files';

export type ExtensionToWordsMessage =
    | { type: 'setLabels'; payload: WordsLabels }
    | { type: 'setWords'; payload: WordsState }
    /** `null` when nobody can say which files the config selects. */
    | { type: 'setFiles'; payload: WordsFiles | null }
    | { type: 'setChecking'; payload: WordsCheck | null }
    /** What came of `addWords`: the words now in the dictionary, and those that are not and why. */
    | { type: 'wordsAdded'; payload: { added: readonly string[]; refused: readonly { word: string; reason: string }[] } };

/** Files to check, as {@link WordsFiles} names them. */
export interface FileCheck {
    paths: string[];
    /** Patterns to add to the config's `exclude` first. */
    exclude: string[];
    /** Also check those among them that only the config's own `exclude` leaves out. */
    setExcludeAside: boolean;
}

export type WordsToExtensionMessage =
    | { type: 'ready' }
    | { type: 'checkWorkspace' }
    | { type: 'checkFiles'; payload: FileCheck }
    /** Make these patterns the config's `include`, and check what they select. */
    | { type: 'checkOnly'; payload: string[] }
    | { type: 'editConfig' }
    | { type: 'addWords'; payload: string[] }
    /** Go to one use of a word, the first being 0. */
    | { type: 'goToUse'; payload: { key: string; use: number } };
