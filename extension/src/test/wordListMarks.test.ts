import { beforeEach, describe, expect, it, vi } from 'vitest';

import { WordListMarks } from '../diagnostics/wordLists';
import { __workspace, languages, Uri } from './__mocks__/vscode';

/** What a mark is, as far as these tests read it. */
interface Mark { range: { start: { line: number } }; message: string }

describe('marks in the word lists', () => {
    const shown = new Map<string, Mark[]>();

    beforeEach(() => {
        shown.clear();
        __workspace.folders = [{ uri: Uri.file('/work'), name: 'work', index: 0 }];
        Object.assign(languages, {
            createDiagnosticCollection: vi.fn(() => ({
                clear: () => { shown.clear(); },
                set: (uri: Uri, marks: Mark[]) => { shown.set(uri.fsPath, marks); },
                dispose() {},
            })),
            registerCodeActionsProvider: vi.fn(() => ({ dispose() {} })),
        });
    });

    const lines = (file: string) => shown.get(file)?.map(mark => mark.range.start.line);

    it('go on every line named, in the workspace or outside', () => {
        new WordListMarks().show([
            { file: '.languagecheck/dictionary.de.txt', lines: [2, 4], message: 'No dictionary.' },
            { file: '.languagecheck/dictionary.de.txt', lines: [7], message: 'Not a word.' },
            { file: '/else/terms.txt', lines: [], message: 'Not read.' },
        ]);
        expect(lines('/work/.languagecheck/dictionary.de.txt')).toEqual([1, 3, 6]);
        expect(lines('/else/terms.txt')).toEqual([0]);
    });

    it('go when the next answer has none', () => {
        const marks = new WordListMarks();
        marks.show([{ file: 'terms.txt', lines: [1], message: 'Not a word.' }]);
        marks.show([]);
        expect(shown.size).toBe(0);
    });
});
