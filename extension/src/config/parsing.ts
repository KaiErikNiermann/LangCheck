/**
 * Reading single values out of a `.languagecheck.*` file.
 *
 * The extension does not parse the whole config -- the core owns that -- but a
 * few keys govern the editor's own behaviour and have to be read here. Kept in
 * a module of its own so they are testable without a VS Code host.
 */

import { parse } from 'yaml';

/**
 * How long after the last keystroke a check runs, when the config says nothing.
 *
 * Matches `performance.debounce_ms` in the core's default config; a
 * `.languagecheck.*` that sets it wins.
 */
export const DEFAULT_DEBOUNCE_MS = 500;

/** Read `performance.debounce_ms` out of a YAML config, if it sets one. */
export function parseDebounceMs(content: string): number {
    const value = valueAt(content, ['performance', 'debounce_ms']);
    return Number.isSafeInteger(value) && (value as number) >= 0 ? value as number : DEFAULT_DEBOUNCE_MS;
}

/**
 * What a config holds at `keys`, or undefined: also when the text does not parse,
 * which the core answers by running with its defaults.
 *
 * YAML 1.2 reads JSON as well, so this serves a `.languagecheck.json` too.
 */
function valueAt(content: string, keys: readonly string[]): unknown {
    let value: unknown;
    try {
        value = parse(content, { logLevel: 'error' });
    } catch {
        return undefined;
    }
    for (const key of keys) {
        if (typeof value !== 'object' || value === null) return undefined;
        value = (value as Record<string, unknown>)[key];
    }
    return value;
}

/** What `dictionaries.add_to` can name besides a file. */
const ADD_TARGET_NAMES: ReadonlySet<string> = new Set(['languagecheck', 'site']);

/** The strings of the list at `keys`. */
function listAt(content: string, ...keys: readonly string[]): Set<string> {
    const value = valueAt(content, keys);
    return new Set(Array.isArray(value) ? value.filter(item => typeof item === 'string') : []);
}

/** Which files a config limits the check to, as it writes them. */
export interface FileScope {
    readonly include: readonly string[];
    readonly exclude: readonly string[];
}

/** `include` and `exclude`. */
export function parseFileScope(content: string): FileScope {
    return { include: [...listAt(content, 'include')], exclude: [...listAt(content, 'exclude')] };
}

/** `languages.latex.skip_environments`. */
export function parseSkipEnvironments(content: string): Set<string> {
    return listAt(content, 'languages', 'latex', 'skip_environments');
}

/** `languages.latex.skip_commands`. */
export function parseSkipCommands(content: string): Set<string> {
    return listAt(content, 'languages', 'latex', 'skip_commands');
}

/** `languages.latex.prose_environments`. */
export function parseProseEnvironments(content: string): Set<string> {
    return listAt(content, 'languages', 'latex', 'prose_environments');
}

/**
 * The wordlists a config names: `dictionaries.paths`, and the file in
 * `dictionaries.add_to` when it is one.
 */
export function parseDictionaryPaths(content: string): Set<string> {
    const paths = listAt(content, 'dictionaries', 'paths');
    const target = valueAt(content, ['dictionaries', 'add_to']);
    if (typeof target === 'string' && !ADD_TARGET_NAMES.has(target)) paths.add(target);
    return paths;
}

/**
 * Where a config has its Hunspell dictionaries: the folders of `search_paths`, and
 * what `dictionary_paths` names, a folder or a file with or without its extension.
 */
export function parsePackPaths(content: string): { folders: Set<string>; named: Set<string> } {
    const byLanguage = valueAt(content, ['engines', 'hunspell', 'dictionary_paths']);
    const named = typeof byLanguage === 'object' && byLanguage !== null ? Object.values(byLanguage) : [];
    return {
        folders: listAt(content, 'engines', 'hunspell', 'search_paths'),
        named: new Set(named.filter(value => typeof value === 'string')),
    };
}

/**
 * The words a wordlist file accepts.
 *
 * Matches the core's own reader: one word per line, `#` starts a comment, and
 * everything is folded to lower case because that is how the dictionary is
 * looked up.
 */
export function parseWordlist(content: string): Set<string> {
    const words = new Set<string>();
    for (const line of content.split('\n')) {
        const word = line.trim();
        if (word === '' || word.startsWith('#')) continue;
        words.add(word.toLowerCase());
    }
    return words;
}

/**
 * The words `after` adds, or null when it also takes some away.
 *
 * Adding a word can only remove spelling findings -- the core applies the
 * dictionary as a suppression after the engines have run. Removing one is the
 * other direction: the finding was dropped inside the core and never reached
 * the editor, so only a real check brings it back.
 */
export function wordsAdded(before: string, after: string): Set<string> | null {
    const had = parseWordlist(before);
    const has = parseWordlist(after);
    for (const word of had) {
        if (!has.has(word)) return null;
    }
    const added = new Set<string>();
    for (const word of has) {
        if (!had.has(word)) added.add(word);
    }
    return added;
}
