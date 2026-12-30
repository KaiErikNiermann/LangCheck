/** Acting on findings: fixing, ignoring, adding to the dictionary, silencing a rule. */
import * as vscode from 'vscode';

import { deactivateRule } from '../config/edits';
import { readConfigToEdit, resolveConfigForEdit, writeConfigText } from '../config/file';
import type { WorkspaceConfigState } from '../config/state';
import { ignoreRequest, ruleIdOf, type DiagId } from '../diagnostics/diagnostic';
import { addWords } from '../diagnostics/dictionary';
import { offsetsOf, type UriKey, uriKey } from '../shared/documents';
import { spanned } from '../shared/ignoreSpan';
import type { Checker } from '../checking/checker';
import type { CoreHandle } from '../core/transport';
import type { DiagnosticActions } from '../diagnostics/actions';
import type { FixTarget } from '../diagnostics/fixTarget';
import type { DiagnosticStore, Suppression } from '../diagnostics/store';
import type { Logger } from '../shared/logger';
import type { InspectorLog } from '../ui/inspectorLog';
import type { SpeedFixPanel } from '../ui/webviews/speedFix';
import { COMMANDS, type CommandHandlers } from './ids';
import { errorMessage } from '../shared/errors';

/** What the finding commands use: VS Code's App provides it, and so does the web extension. */
export interface DiagnosticsCommandDeps {
    readonly log: Pick<Logger, 'debug' | 'error'>;
    readonly store: DiagnosticStore;
    readonly suppression: Suppression;
    readonly inspectorLog: InspectorLog;
    readonly configState: Pick<WorkspaceConfigState, 'seen'>;
    readonly fixTarget: FixTarget;
    readonly core: CoreHandle & { initialize(): Promise<void> };
    readonly checker: Pick<Checker, 'check'>;
    readonly actions: Pick<DiagnosticActions, 'applyFix' | 'ignore' | 'fixAllSpelling'>;
    readonly speedFix: Pick<SpeedFixPanel, 'sendLoading' | 'reveal'>;
}

export function diagnosticsCommands(app: DiagnosticsCommandDeps) {
    const { log, store, suppression, inspectorLog, configState, fixTarget, core, checker, actions, speedFix } = app;

    return {
        [COMMANDS.ignoreDiagnostic]: async (diagnosticId: DiagId) => {
            await actions.ignore(diagnosticId);
        },
        /**
         * Silence every engine over one span.
         *
         * Each finding is fingerprinted separately, because that is what the
         * ignore store holds and what makes the suppression survive a reload. The
         * span is only how they are chosen.
         *
         * Called with no arguments from the palette, where the editor's own
         * selection is the span.
         */
        [COMMANDS.ignoreSelection]: async (uriText?: UriKey, startOffset?: number, endOffset?: number) => {
            const editor = uriText === undefined
                ? vscode.window.activeTextEditor
                : vscode.window.visibleTextEditors.find(e => uriKey(e.document.uri) === uriText)
                    ?? vscode.window.activeTextEditor;
            if (!editor || !core.client) return;

            const document = editor.document;
            const uri = uriKey(document.uri);
            const diagnostics = store.get(uri);
            if (!diagnostics || diagnostics.length === 0) return;
            // Fingerprints are taken at each finding's range: after an edit
            // they would describe other text. Re-check, and ask again then.
            if (!store.isCurrent(document)) {
                inspectorLog.push('info', 'ignoreSelection', 'The findings are out of date: re-checking instead');
                void checker.check(document);
                return;
            }

            const selected = offsetsOf(document, editor.selection);
            const start = startOffset ?? selected.start;
            const end = endOffset ?? selected.end;
            const chosen = spanned(
                { start, end },
                diagnostics.map((d, index) => ({
                    ...offsetsOf(document, d.range),
                    index,
                })),
            );
            if (chosen.length === 0) {
                vscode.window.showInformationMessage(
                    vscode.l10n.t('Nothing to ignore in the selection.'),
                );
                return;
            }

            const text = document.getText();
            const generation = store.generationOf(uri);
            for (const { index } of chosen) {
                const diagnostic = diagnostics[index];
                if (!diagnostic) continue;
                await core.client.sendRequest(ignoreRequest(diagnostic, document, text));
            }

            // Only over the list this started from: a check that landed
            // while the core was answering has the newer one.
            if (store.holds(uri, generation)) {
                const silenced = new Set(chosen.map(c => c.index));
                store.write(uri, document.uri, diagnostics.filter((_, index) => !silenced.has(index)));
                store.notify();
            }
            inspectorLog.push(
                'info',
                'ignoreSelection',
                `Ignoring ${chosen.length} issue(s) over the selection`,
            );
        },
        [COMMANDS.fixAllSpellingInFile]: async (uri: UriKey, word: string, replacement: string) => {
            await actions.fixAllSpelling(word, replacement, uri);
        },
        [COMMANDS.fixAllSpellingInWorkspace]: async (word: string, replacement: string) => {
            await actions.fixAllSpelling(word, replacement);
        },
        [COMMANDS.addToDictionary]: async (word: string) => {
            if (!core.client) return;
            speedFix.sendLoading(true);
            const t0 = performance.now();
            log.debug('addToDictionary', { word });
            inspectorLog.push('info', 'addToDictionary', `Sending request for "${word}"`);
            try {
                const editor = fixTarget.findEditor();
                const { refused, resolved } = await addWords(app, [word], editor ? [editor.document] : []);
                const refusal = refused[0];
                const elapsed = { durationMs: performance.now() - t0 };
                if (refusal === undefined) {
                    const extra = resolved > 1 ? vscode.l10n.t(' ({0} occurrences resolved)', resolved) : '';
                    vscode.window.showInformationMessage(vscode.l10n.t('Added "{0}" to dictionary', word) + extra);
                    inspectorLog.push('info', 'addToDictionary', `Done, ${resolved} finding(s) resolved`, elapsed);
                } else if (refusal.reason) {
                    // Without a reason the request was dropped, and whoever dropped it has said so.
                    inspectorLog.push('error', 'addToDictionary', refusal.reason, elapsed);
                    log.error('addToDictionary failed', { word, error: refusal.reason });
                    vscode.window.showErrorMessage(vscode.l10n.t('Failed to add word: {0}', refusal.reason));
                }
            } finally {
                speedFix.sendLoading(false);
            }
        },
        [COMMANDS.deactivateRule]: async (ruleId: string) => {
            const workspaceFolder = vscode.workspace.workspaceFolders?.[0];
            if (!workspaceFolder) return;

            const targetUri = await resolveConfigForEdit(workspaceFolder);

            try {
                const edit = deactivateRule(await readConfigToEdit(targetUri), ruleId);
                const alreadyDeactivated = edit.alreadyDeactivated;
                if (!alreadyDeactivated) {
                    await writeConfigText(targetUri, edit.content);
                    // Applied below. Left to the watcher, which can miss a write
                    // made just after startup, putting the old text back would
                    // look like no change, and the rule would stay silenced.
                    configState.seen = { state: 'present', text: edit.content };
                }

                // Suppress this rule in any in-flight check results
                suppression.rules.add(ruleId);

                // Immediately remove matching diagnostics from all open documents
                for (const [uri, diagnostics] of store) {
                    const remaining = diagnostics.filter(d => {
                        return ruleIdOf(d, '') !== ruleId;
                    });
                    if (remaining.length !== diagnostics.length) {
                        store.write(uri, vscode.Uri.parse(uri), remaining);
                    }
                }
                store.notify();

                vscode.window.showInformationMessage(
                    alreadyDeactivated
                        ? vscode.l10n.t('Rule "{0}" is already deactivated in project config', ruleId)
                        : vscode.l10n.t('Rule "{0}" deactivated in project config', ruleId)
                );

                // The diagnostics for this rule are already gone, filtered out
                // just above. The core still has to learn about the new config,
                // but nothing on screen is waiting on it -- and re-checking here
                // would clear every diagnostic in the window to arrive back at
                // what is already drawn. The file watcher reaches the same
                // conclusion for a config edited by hand.
                await core.initialize();
                suppression.rules.delete(ruleId);
            } catch (err) {
                vscode.window.showErrorMessage(vscode.l10n.t('Failed to deactivate rule: {0}', errorMessage(err)));
            }
        },
        [COMMANDS.applyFix]: async (diagnosticId: DiagId, suggestion: string) => {
            await actions.applyFix(diagnosticId, suggestion);
        },
    } satisfies CommandHandlers;
}
