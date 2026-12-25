/** Acting on findings: fixing, ignoring, adding to the dictionary, silencing a rule. */
import * as vscode from 'vscode';

import { deactivateRule } from '../config/edits';
import { readTextOrEmpty, resolveConfigForEdit, writeConfigText } from '../config/file';
import type { WorkspaceConfigState } from '../config/state';
import { ignoreRequest, isSpelling, ruleIdOf, type DiagId } from '../diagnostics/diagnostic';
import { uriKey, type UriKey } from '../shared/documents';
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

            const start = startOffset ?? document.offsetAt(editor.selection.start);
            const end = endOffset ?? document.offsetAt(editor.selection.end);
            const chosen = spanned(
                { start, end },
                diagnostics.map((d, index) => ({
                    start: document.offsetAt(d.range.start),
                    end: document.offsetAt(d.range.end),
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
                const response = await core.client.sendRequest({
                    addDictionaryWord: { word }
                });
                const rpcMs = performance.now() - t0;
                if (response.ok) {
                    inspectorLog.push('info', 'addToDictionary', `Server confirmed "${word}"`, { durationMs: rpcMs });
                    // Suppress this word in any in-flight check results until the re-check completes
                    const wordLower = word.toLowerCase();
                    suppression.words.add(wordLower);
                    // Optimistic removal: remove all spelling diagnostics for this word immediately
                    const editor = fixTarget.findEditor();
                    let removedCount = 0;
                    if (editor) {
                        const uri = uriKey(editor.document.uri);
                        const diagnostics = store.get(uri);
                        if (diagnostics) {
                            const remaining = diagnostics.filter(d => {
                                const diagWord = editor.document.getText(d.range);
                                if (isSpelling(d) && diagWord.toLowerCase() === wordLower) {
                                    removedCount++;
                                    return false;
                                }
                                return true;
                            });
                            store.write(uri, editor.document.uri, remaining);
                            store.notify();
                        }
                        inspectorLog.push('debug', 'addToDictionary', `Removed ${removedCount} diagnostics, re-checking`);
                        // Full re-check for consistency (dictionary is now server-side updated)
                        await checker.check(editor.document);
                        suppression.words.delete(wordLower);
                    }
                    const extra = removedCount > 1 ? vscode.l10n.t(' ({0} occurrences resolved)', removedCount) : '';
                    vscode.window.showInformationMessage(vscode.l10n.t('Added "{0}" to dictionary', word) + extra);
                    inspectorLog.push('info', 'addToDictionary', `Done`, { durationMs: performance.now() - t0 });
                } else if (response.error) {
                    inspectorLog.push('error', 'addToDictionary', `Server error: ${response.error.message}`, { durationMs: rpcMs });
                    vscode.window.showErrorMessage(vscode.l10n.t('Failed to add word: {0}', response.error.message ?? ''));
                }
            } catch (err) {
                const errStr = String(err);
                inspectorLog.push('error', 'addToDictionary', errStr, { durationMs: performance.now() - t0 });
                log.error('addToDictionary failed', { word, error: errStr });
                vscode.window.showErrorMessage(vscode.l10n.t('Failed to add word: {0}', errStr));
            } finally {
                speedFix.sendLoading(false);
            }
        },
        [COMMANDS.deactivateRule]: async (ruleId: string) => {
            const workspaceFolder = vscode.workspace.workspaceFolders?.[0];
            if (!workspaceFolder) return;

            const targetUri = await resolveConfigForEdit(workspaceFolder);

            try {
                const edit = deactivateRule(await readTextOrEmpty(targetUri), ruleId);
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
                vscode.window.showErrorMessage(vscode.l10n.t('Failed to deactivate rule: {0}', String(err)));
            }
        },
        [COMMANDS.applyFix]: async (diagnosticId: DiagId, suggestion: string) => {
            await actions.applyFix(diagnosticId, suggestion);
        },
    } satisfies CommandHandlers;
}
