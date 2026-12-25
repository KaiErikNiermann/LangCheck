/** A document edited since its check, and a finding made before that, for the tests of what acts on one. */
import type * as vscode from 'vscode';

import type { ExtendedDiagnostic } from '../diagnostics/diagnostic';
import { Position, Range, Uri } from './__mocks__/vscode';

/** A one-line-per-entry document, with VS Code's clamping reads and throwing `lineAt`. */
export function textDocument(...lines: string[]) {
    const line = (n: number) => lines[n] ?? '';
    const clamp = (p: Position) => (p.line < lines.length ? p : new Position(lines.length - 1, line(lines.length - 1).length));
    const validateRange = (r: Range) => new Range(clamp(r.start), clamp(r.end));
    return {
        uri: Uri.file('/w/a.md'), fileName: '/w/a.md', languageId: 'markdown', version: 2,
        lineCount: lines.length,
        getText(r?: Range) {
            if (!r) return lines.join('\n');
            const { start, end } = validateRange(r);
            return line(start.line).slice(start.character, end.character);
        },
        lineAt(n: number) {
            if (n >= lines.length) throw new Error('Illegal value for `line`');
            return { text: line(n) };
        },
    } as unknown as vscode.TextDocument;
}

export function finding(lineNumber: number, start: number, found: string): ExtendedDiagnostic {
    return {
        range: new Range(new Position(lineNumber, start), new Position(lineNumber, start + found.length)),
        message: 'Misspelled', severity: 1, unifiedId: 'spelling.typo', suggestions: ['receive'],
        found, word: found,
    } as unknown as ExtendedDiagnostic;
}
