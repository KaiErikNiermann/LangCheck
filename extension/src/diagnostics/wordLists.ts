/**
 * Marks in the word lists: the lines the core can make no use of.
 *
 * A line such as `Zorbhaus/Haus` does nothing for the forms of the word while the
 * dictionary of its language is missing, and only the core's log said so. The marks
 * are on the files, open or not, so the Problems panel has them too.
 */
import * as path from 'path';
import * as vscode from 'vscode';

import { COMMANDS, commandLink } from '../commands/ids';
import type { languagecheck } from '../proto/checker';

const CODE = 'languagecheck.word-list';

/** A mark, and the language whose dictionary would solve it. */
class WordListMark extends vscode.Diagnostic {
    override readonly source = 'language-check';
    override readonly code = CODE;

    constructor(range: vscode.Range, message: string, readonly installLanguage: string) {
        super(range, message, vscode.DiagnosticSeverity.Warning);
    }
}

/** The whole of a line, from 0; VS Code ends it where the text does. */
function wholeLine(line: number): vscode.Range {
    return new vscode.Range(new vscode.Position(line, 0), new vscode.Position(line, 10_000));
}

export class WordListMarks implements vscode.Disposable {
    private readonly marks = vscode.languages.createDiagnosticCollection('language-check-word-lists');
    private readonly provider = vscode.languages.registerCodeActionsProvider(
        { scheme: 'file' },
        { provideCodeActions: (document, range) => this.actions(document, range) },
        { providedCodeActionKinds: [vscode.CodeActionKind.QuickFix] },
    );

    /** Show `problems`, which are all there are, in place of those before. */
    show(problems: readonly languagecheck.WordListProblem.$Properties[]): void {
        const folder = vscode.workspace.workspaceFolders?.[0];
        this.marks.clear();
        const byFile = new Map<string, WordListMark[]>();
        for (const { file, lines, message, installLanguage } of problems) {
            if (!file || !folder) continue;
            const target = path.isAbsolute(file) ? vscode.Uri.file(file) : vscode.Uri.joinPath(folder.uri, file);
            const marks = byFile.get(target.toString()) ?? [];
            byFile.set(target.toString(), marks);
            // One about the file as a whole goes on its first line.
            for (const line of lines?.length ? lines : [1]) {
                marks.push(new WordListMark(wholeLine(line - 1), message ?? '', installLanguage ?? ''));
            }
            this.marks.set(target, marks);
        }
    }

    private actions(document: vscode.TextDocument, range: vscode.Range): vscode.CodeAction[] {
        const here = (this.marks.get(document.uri) ?? [])
            .filter((mark): mark is WordListMark => mark instanceof WordListMark)
            .filter(mark => mark.installLanguage !== '' && mark.range.intersection(range) !== undefined);
        return [...new Set(here.map(mark => mark.installLanguage))].map(language => {
            const action = new vscode.CodeAction(
                vscode.l10n.t('Install the {0} dictionary', language),
                vscode.CodeActionKind.QuickFix,
            );
            action.command = commandLink(COMMANDS.installPack, vscode.l10n.t('Install dictionary'), language);
            action.diagnostics = here.filter(mark => mark.installLanguage === language);
            action.isPreferred = true;
            return action;
        });
    }

    dispose(): void {
        this.marks.dispose();
        this.provider.dispose();
    }
}
