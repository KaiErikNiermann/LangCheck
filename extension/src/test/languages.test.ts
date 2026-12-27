import { readFileSync } from 'node:fs';
import * as path from 'node:path';
import { describe, expect, it } from 'vitest';
import type * as vscode from 'vscode';

import { checkableFilesGlob, checkedLanguageId, isCheckableIn } from '../checking/languages';

const document = (fileName: string, languageId: string) => ({ fileName, languageId }) as vscode.TextDocument;

describe('checkedLanguageId', () => {
    it.each([
        // VS Code has no Typst of its own.
        ['/w/a.typ', 'plaintext', 'typst'],
        ['/w/a.rst', 'restructuredtext', 'rst'],
        ['/w/A.TYP', 'plaintext', 'typst'],
        // What the user chose for the file wins.
        ['/w/a.typ', 'markdown', 'markdown'],
        // A schema's own extension: the core works it out from the path.
        ['/w/a.adoc', 'plaintext', 'plaintext'],
        ['Untitled-1', 'markdown', 'markdown'],
    ])('%s, %s in VS Code, is checked as %s', (fileName, languageId, checkedAs) => {
        expect(checkedLanguageId(document(fileName, languageId))).toBe(checkedAs);
    });

    it('knows every extension the core knows, and as the same language', () => {
        const source = readFileSync(path.join(__dirname, '../../../rust-core/src/languages.rs'), 'utf8');
        const table = /const BUILTIN_EXTENSIONS[^=]*= &\[(.*?)\n\];/s.exec(source)?.[1] ?? '';
        const core = [...table.matchAll(/\("(\w+)", "(\w+)"\)/g)];
        expect(core.length).toBeGreaterThan(10);
        for (const [, extension, language] of core) {
            expect([extension, checkedLanguageId(document(`/w/a.${extension}`, 'plaintext'))]).toEqual([extension, language]);
            expect(path.matchesGlob(`w/a.${extension}`, checkableFilesGlob(new Set()))).toBe(true);
        }
    });
});

it('checkableFilesGlob takes in the extensions schemas add', () => {
    const glob = checkableFilesGlob(new Set(['adoc']));
    for (const file of ['a.adoc', 'b/a.md', 'README.MD', 'paper.Rnw', 'b/a.Typ']) {
        expect([file, path.matchesGlob(file, glob)]).toEqual([file, true]);
    }
    expect(path.matchesGlob('a.txt', glob)).toBe(false);
});

describe('isCheckableIn', () => {
    it.each([
        ['/w/a.md', 'markdown', true],
        // Known by what the file is called alone.
        ['/w/a.typ', 'plaintext', true],
        ['/w/a.rst', 'restructuredtext', true],
        ['/w/a.adoc', 'plaintext', true],
        ['/w/a.txt', 'plaintext', false],
        ['/w/a.ts', 'typescript', false],
        ['Untitled-1', 'plaintext', false],
        // A REST Client request, not reStructuredText.
        ['/w/a.rest', 'http', false],
    ])('%s, %s in VS Code: %s', (fileName, languageId, checkable) => {
        expect(isCheckableIn(document(fileName, languageId), new Set(['adoc']))).toBe(checkable);
    });
});
