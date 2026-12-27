import * as path from 'path';
import type * as vscode from 'vscode';

/**
 * Canonical language IDs with built-in tree-sitter support, plus known VS Code
 * language ID aliases that map to a canonical ID.
 */
export const SUPPORTED_LANGUAGES: readonly string[] = [
    'markdown', 'html', 'latex', 'forester', 'tinylang', 'rst', 'sweave', 'bibtex', 'org', 'typst', 'mdx', 'xhtml',
];

/**
 * The language each file extension is written in, as the core maps them
 * (`BUILTIN_EXTENSIONS` in rust-core/src/languages.rs).
 */
const LANGUAGE_OF_EXTENSION: ReadonlyMap<string, string> = new Map([
    ['md', 'markdown'], ['markdown', 'markdown'], ['mdx', 'markdown'],
    ['html', 'html'], ['htm', 'html'], ['xhtml', 'html'],
    ['tex', 'latex'], ['latex', 'latex'], ['ltx', 'latex'],
    ['tree', 'forester'], ['tiny', 'tinylang'],
    ['rst', 'rst'], ['rest', 'rst'],
    ['rnw', 'sweave'], ['bib', 'bibtex'], ['org', 'org'], ['typ', 'typst'],
]);

function extensionOf(document: vscode.TextDocument): string {
    return path.extname(document.fileName).replace(/^\./, '').toLowerCase();
}

/**
 * The language to check a document as.
 *
 * VS Code only knows a format some extension registers: without one, a Typst
 * file is `plaintext`, which the core would read as Markdown. The file's
 * extension says what it is then.
 */
export function checkedLanguageId(document: vscode.TextDocument): string {
    if (SUPPORTED_LANGUAGES.includes(document.languageId)) return document.languageId;
    return LANGUAGE_OF_EXTENSION.get(extensionOf(document)) ?? document.languageId;
}

/**
 * A glob for every file there is a grammar or a schema for.
 *
 * A glob tells `README.MD` from `README.md`, which nothing else here does, so
 * each letter is written in both cases.
 */
export function checkableFilesGlob(schemaExtensions: ReadonlySet<string>): string {
    const inAnyCase = (extension: string) =>
        extension.replace(/[a-z]/giu, letter => `[${letter.toLowerCase()}${letter.toUpperCase()}]`);
    const extensions = [...LANGUAGE_OF_EXTENSION.keys(), ...schemaExtensions].map(extension => inAnyCase(extension));
    return `**/*.{${extensions.join(',')}}`;
}

/**
 * The document selector the providers register for: every file. They answer
 * from the findings kept for a document, so one that is not checked gets
 * nothing, and a file only a schema handles gets its fixes, also when the
 * schema is written later. The languages are named for the browser extension,
 * where a document has no file. A fresh array each call, as registration takes one.
 */
export function supportedLanguageSelector(): { language?: string; pattern?: string }[] {
    return [...SUPPORTED_LANGUAGES.map(language => ({ language })), { pattern: '**' }];
}

/**
 * Whether this extension should check a document.
 *
 * Two ways to qualify. VS Code's language id, and the file's extension,
 * for a format VS Code has no id for: a Typst file without an extension
 * for it is `plaintext`, reStructuredText goes by `restructuredtext`, and
 * what an SLS schema handles has no id at all.
 */
export function isCheckableIn(document: vscode.TextDocument, schemaExtensions: ReadonlySet<string>): boolean {
    if (SUPPORTED_LANGUAGES.includes(document.languageId)) return true;
    const extension = extensionOf(document);
    if (schemaExtensions.has(extension)) return true;
    // `.rest` is also what the REST Client extension keeps its requests in.
    return LANGUAGE_OF_EXTENSION.has(extension) && document.languageId !== 'http';
}
