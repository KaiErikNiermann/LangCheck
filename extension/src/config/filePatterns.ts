/**
 * The patterns of `include`, read as the core reads them.
 *
 * The core decides which files are checked, in `rust-core/src/path_filter.rs`.
 * The unknown-words panel filters by the same patterns as one types, so it
 * reads them here. The table that filePatterns.test.ts holds this to is what the
 * core itself answers. Without imports, so the panel's own build can use it.
 */

/** A glob that cannot be read. */
class Unreadable extends Error {}

const literal = (text: string): string => text.replace(/[\\^$.*+?()[\]{}|/]/g, String.raw`\$&`);

/** The same inside a class, where a `-` has a meaning. */
const member = (text: string): string => literal(text).replace('-', String.raw`\-`);

/** Escape glob metacharacters so a file name matches only itself. */
export const globEscape = (name: string): string => name.replace(/[*?[\]{}]/g, '[$&]');

/** The folders `path` is in, the outermost first. */
const foldersOf = (path: string): string[] =>
    path.split('/').slice(0, -1).map((_, at, names) => names.slice(0, at + 1).join('/'));

/**
 * The `exclude` patterns that take the files `out` away from `files`, and no
 * other of them. A folder that loses all of its several files is one pattern.
 */
export function excludesFor(out: ReadonlySet<string>, files: readonly string[]): string[] {
    const kept = new Set(files.filter(path => !out.has(path)).flatMap(path => foldersOf(path)));
    const sizes = new Map<string, number>();
    for (const folder of files.flatMap(path => foldersOf(path))) sizes.set(folder, (sizes.get(folder) ?? 0) + 1);
    const patterns = files.filter(path => out.has(path)).map(path =>
        globEscape(foldersOf(path).find(folder => !kept.has(folder) && (sizes.get(folder) ?? 0) > 1) ?? path));
    return [...new Set(patterns)].sort((a, b) => a.localeCompare(b));
}

/** Whether `value` is meant as a pattern, rather than as a part of a path. */
export const hasWildcard = (value: string): boolean => /[*?{]/.test(value);

/** How many patterns one with braces may stand for, and how deep they may nest. */
const MOST_ALTERNATIVES = 1000;
const DEEPEST_BRACES = 8;

/** A `[…]` in its three parts; a `]` in the first place is one of the characters. */
const CLASS = /\[([!^]|(?![!^]))([^][^\]]*)\]/uy;

/** `pattern` once for each choice its braces offer. */
function alternatives(pattern: string): string[] {
    let at = 0;
    const read = (depth: number): string[] => {
        if (depth > DEEPEST_BRACES) throw new Unreadable();
        const done: string[] = [];
        let open = [''];
        while (at < pattern.length) {
            const char = String.fromCodePoint(pattern.codePointAt(at) ?? 0);
            CLASS.lastIndex = at;
            const text = char === '[' ? CLASS.exec(pattern)?.[0] : char;
            if (text === undefined) throw new Unreadable();
            at += text.length;
            if (char === '}') {
                if (depth === 0) throw new Unreadable();
                return [...done, ...open];
            }
            if (char === ',' && depth > 0) {
                done.push(...open);
                open = [''];
                continue;
            }
            const endings = char === '{' ? read(depth + 1) : [text];
            if (done.length + open.length * endings.length > MOST_ALTERNATIVES) throw new Unreadable();
            open = open.flatMap(start => endings.map(end => start + end));
        }
        if (depth > 0) throw new Unreadable();
        return open;
    };
    return read(0);
}

/** What is between the brackets of a class, as the source of a regular expression. */
function classSource(characters: string): string {
    const chars = [...characters];
    let source = '';
    for (let at = 0; at < chars.length; at += 1) {
        const from = chars[at] ?? '';
        const to = chars[at + 2];
        if (chars[at + 1] !== '-' || to === undefined) {
            source += member(from);
            continue;
        }
        // From a later character to an earlier one, there is none between them.
        if ((from.codePointAt(0) ?? 0) <= (to.codePointAt(0) ?? 0)) source += `${member(from)}-${member(to)}`;
        at += 2;
    }
    return source;
}

/** A glob without braces, whose `**` are all whole folders and never two in a row, as the source of a regular expression. */
function regexOf(glob: string): string {
    let source = '';
    for (let at = 0; at < glob.length;) {
        const char = String.fromCodePoint(glob.codePointAt(at) ?? 0);
        CLASS.lastIndex = at;
        const [text, negated, characters] = (char === '[' && CLASS.exec(glob)) || [char];
        if (characters !== undefined) {
            // No class stands for the end of a folder's name.
            source += `(?!/)[${negated ? '^' : ''}${classSource(characters)}]`;
        } else if (glob.startsWith('**', at)) {
            source += at + 2 === glob.length ? '.*' : '(?:.*/)?';
            at += 2;
        } else {
            source += { '*': '[^/]*', '?': '[^/]' }[char] ?? literal(char);
        }
        at += text.length;
    }
    return source;
}

/** The folders and the name `path` is written with, each `**` a folder of its own. */
function segmentsOf(path: string): string[] {
    if (path.startsWith('/')) throw new Unreadable();
    return path.split('/').filter(segment => segment !== '' && segment !== '.').flatMap(segment => {
        if (segment === '..') throw new Unreadable();
        // `**.md` means every `.md` file, at any depth.
        const read = /^\*\*[^*]/.test(segment) ? ['**', segment.slice(1)] : [segment];
        const last = read.at(-1) ?? '';
        if (last !== '**' && last.includes('**')) throw new Unreadable();
        return read;
    });
}

/** The regular expressions for `path`, one of the choices a pattern offers. */
function sourcesOf(path: string): string[] {
    const segments = segmentsOf(path).filter((segment, at, all) => segment !== '**' || all[at - 1] !== '**');
    if (segments.length === 0) return ['.*'];
    // A name without a wildcard stands for the folder of that name as well.
    const isName = !/[*?]/.test((segments.at(-1) ?? '').replace(/\[[^\]]*\]?/g, ''));
    const glob = segments.join('/');
    return [regexOf(glob), ...(isName ? [regexOf(`${glob}/**`)] : [])];
}

/**
 * Which files `pattern` selects in `include`, by their path in the workspace,
 * or `undefined` when it cannot be read.
 */
export function filePattern(pattern: string): ((path: string) => boolean) | undefined {
    try {
        const sources = alternatives(pattern.replaceAll('\\', '/')).filter(path => path !== '').flatMap(path => sourcesOf(path));
        if (pattern.trim() === '' || sources.length === 0) return undefined;
        // eslint-disable-next-line security/detect-non-literal-regexp -- every character of the pattern is escaped or translated above
        const expression = new RegExp(`^(?:${sources.join('|')})$`, 'su');
        return file => expression.test(file);
    } catch {
        return undefined;
    }
}
