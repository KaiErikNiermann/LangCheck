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

/** A glob for every file there is a grammar or a schema for. */
export function checkableFilesGlob(schemaExtensions: ReadonlySet<string>): string {
    const extensions = [...LANGUAGE_OF_EXTENSION.keys(), 'Rnw', ...schemaExtensions];
    return `**/*.{${extensions.join(',')}}`;
}

/** The document selector the providers register for. A fresh array each call, as registration takes one. */
export function supportedLanguageSelector(): { language: string }[] {
    return SUPPORTED_LANGUAGES.map(lang => ({ language: lang }));
}

/**
 * Whether this extension should check a document.
 *
 * Two ways to qualify. VS Code's language id, for the formats there are
 * grammars for -- and the file's extension, for the ones only an SLS
 * schema handles. A schema language has no language id in VS Code, so
 * checking the id alone made every schema unreachable from the editor
 * however correct it was: the core would have used it, and was never
 * asked.
 */
export function isCheckableIn(document: vscode.TextDocument, schemaExtensions: ReadonlySet<string>): boolean {
    if (SUPPORTED_LANGUAGES.includes(document.languageId)) return true;
    const extension = extensionOf(document);
    return extension.length > 0 && schemaExtensions.has(extension);
}
