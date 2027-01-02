/**
 * Checking one document: asking the core, and putting the answer on screen.
 */
import * as vscode from 'vscode';

import { COMMANDS, executeCommand } from '../commands/ids';
import { CoreCrashedError, CoreStoppedError, type CoreHandle, type CoreTransport } from '../core/transport';
import { ruleIdOf, type ExtendedDiagnostic } from '../diagnostics/diagnostic';
import type { DiagnosticStore, Suppression } from '../diagnostics/store';
import type { Logger } from '../shared/logger';
import type { InspectorLog } from '../ui/inspectorLog';
import type { StatusBars } from '../ui/statusBars';
import { getSetting } from '../config/settings';
import type { languagecheck } from '../proto/checker';
import { foreignKey, foreignToWire, type ForeignFinding } from './foreign';
import { byteToCharConverter } from './offsets';
import { checkedLanguageId } from './languages';
import { keepFoundText, positionsIn, toDiagnostic, toInspectorRanges, toNameSpans } from './response';
import type { CheckResults } from './results';
import { CheckSlots } from './scheduler';
import { WindowedFindings, windowsFor, type ByteWindow } from './windows';
import { findOpenDocument, uriKey, type UriKey } from '../shared/documents';
import { basename } from '../shared/paths';

/** What a check did, for the caller that asked for it. */
export interface CheckOutcome {
    /** How many diagnostics the document ended up with. */
    diagnostics: number;
    /**
     * Whether the engines ran, or the core served the result it already had.
     *
     * Reported by the core rather than guessed from elapsed time: "fast" and
     * "cached" are not the same claim, and only one of them is checkable.
     */
    servedFromCache: boolean;
}

/** What the rest of the extension is told while a check lands, at the points it always was. */
export interface CheckObserver {
    /** A check of `document` landed: its extraction, timings and summary are in CheckResults. */
    checkRecorded(document: vscode.TextDocument, timings: { name: string; durationMs: number }[]): void;
    /** The core reported engine health, now in CheckResults. */
    healthUpdated(): void;
    /** Diagnostics were published for a document. */
    diagnosticsPublished(diagnostics: readonly ExtendedDiagnostic[]): void;
}

export interface CheckerDeps {
    readonly core: CoreHandle;
    readonly log: Pick<Logger, 'debug' | 'warn' | 'error'>;
    readonly store: DiagnosticStore;
    readonly suppression: Suppression;
    readonly results: CheckResults;
    readonly statusBars: Pick<StatusBars, 'setChecking' | 'updateHealth' | 'updateInsights'>;
    readonly inspectorLog: InspectorLog;
    readonly observer: CheckObserver;
    /** Whether a down LanguageTool can be restarted from here (a Docker Compose setup in VS Code; never on the web). */
    readonly languageToolRestartable: () => boolean;
    /** Where the user is in `document` (a character offset: the cursor, or the top of the view), for a progressive check to start there. */
    readonly focusOf?: (document: vscode.TextDocument) => number | undefined;
    /**
     * What checkers other than ours found in `document` now (a host page's
     * own spellchecker, on the web), in string offsets of its current text.
     * Read with the text, so they describe the same text the check sends.
     */
    readonly foreignOf?: (document: vscode.TextDocument) => readonly ForeignFinding[];
}

const utf8 = new TextEncoder();
/** The window sizes `check.windowBytes` may set (package.json says the same). */
const MIN_WINDOW_BYTES = 1024;
const MAX_WINDOW_BYTES = 1024 * 1024;

/**
 * Max simultaneous CheckProse RPCs, to avoid flooding the server (each
 * LanguageTool check holds the orchestrator mutex for seconds).
 */
const MAX_CONCURRENT_CHECKS = 3;

export class Checker {
    private readonly slots = new CheckSlots(MAX_CONCURRENT_CHECKS);
    /** Checks currently running, keyed by document URI, with the text and foreign findings they cover. */
    private readonly inFlight = new Map<string, { text: string; foreign: string; result: Promise<number> }>();
    /** See {@link takeCutOff}. */
    private readonly cutOff = new Set<UriKey>();
    /** The text of each document that was being checked when the core died, and how often. */
    private readonly crashes = new Map<UriKey, { text: string; count: number }>();
    /**
     * The newest check started per document URI. Checks run concurrently, so
     * an older one can finish after a newer one, and its answer must not
     * replace the newer answer on screen.
     */
    private readonly latest = new Map<string, number>();
    private generation = 0;
    private ltDownNotificationShown = false;

    constructor(private readonly deps: CheckerDeps) {}

    /** The documents whose check the core was stopped under, or not ready for, each handed out once. */
    takeCutOff(): vscode.TextDocument[] {
        const documents = [...this.cutOff].flatMap(uri => findOpenDocument(uri) ?? []);
        this.cutOff.clear();
        return documents;
    }

    /**
     * Whether the core has died twice over `document` as it reads now. Checking
     * it again unasked would only restart the core for ever.
     */
    keepsCrashing(document: vscode.TextDocument): boolean {
        const crash = this.crashes.get(uriKey(document.uri));
        return crash !== undefined && crash.count > 1 && crash.text === document.getText();
    }

    /** Count a crash under a check of `text`, and say whether it was the first. */
    private firstCrash(uri: UriKey, text: string): boolean {
        const before = this.crashes.get(uri);
        const count = before?.text === text ? before.count + 1 : 1;
        this.crashes.set(uri, { text, count });
        return count === 1;
    }

    /**
     * Forget every running check, for a config change.
     *
     * A check is joined by its text alone, and the text does not change when the
     * config does: without this, the recheck after a reload joins a check sent
     * under the old config, publishes that answer, and the file then counts as
     * checked. Clearing {@link latest} also makes the old checks drop their
     * answers instead of publishing them into the cleared store.
     */
    invalidate(): void {
        this.inFlight.clear();
        this.latest.clear();
    }

    /**
     * Check a document, joining a check already running over the exact same text
     * instead of starting a second one. Returns the number of issues found, or -1
     * on error.
     *
     * Many things ask for a re-check — an edit, a save, a just-applied fix, the
     * SpeedFix or Inspector panel opening — and on a large document a check takes
     * seconds. Without coalescing, those requests pile up behind the concurrency
     * limiter and each one re-derives an answer that is already on its way, so the
     * latency the user sees is the queue depth times the real cost.
     */
    async check(document: vscode.TextDocument): Promise<number> {
        const { core, inspectorLog } = this.deps;
        // A client that has given up restarting can never answer. Bail out before
        // taking a concurrency slot, or a down core starves the slots for a full
        // request timeout each and every queued check backs up behind it.
        if (!core.client?.isRunning) {
            const reason = core.client?.lastFailure;
            if (reason) {
                inspectorLog.push('error', 'checkDocument', `Core unavailable: ${reason}`, {
                    details: basename(document.fileName),
                });
            }
            return -1;
        }

        const t0 = performance.now();
        const textContent = document.getText();
        const foreign = this.deps.foreignOf?.(document) ?? [];
        const foreignAt = foreignKey(foreign);
        const version = document.version;
        const readMs = performance.now() - t0;

        const uri = uriKey(document.uri);
        const inFlight = this.inFlight.get(uri);
        if (inFlight?.text === textContent && inFlight.foreign === foreignAt) {
            inspectorLog.push('debug', 'checkDocument', `Joining in-flight check for ${basename(document.fileName)}`);
            return inFlight.result;
        }

        const generation = ++this.generation;
        this.latest.set(uri, generation);
        const result = this.run(document, core.client, textContent, foreign, version, readMs, generation);
        this.inFlight.set(uri, { text: textContent, foreign: foreignAt, result });
        try {
            return await result;
        } finally {
            // Clear only our own entry: if the text changed mid-flight a newer check
            // has already claimed the slot and must stay joinable.
            if (this.inFlight.get(uri)?.result === result) {
                this.inFlight.delete(uri);
            }
            if (this.latest.get(uri) === generation) {
                this.latest.delete(uri);
            }
        }
    }

    /** Check a document that only the config's own `exclude` turns away, and keep checking it until a reload. */
    checkExcluded(document: vscode.TextDocument): Promise<number> {
        const uri = uriKey(document.uri);
        if (!this.deps.results.excludeSetAside.has(uri)) {
            this.deps.results.excludeSetAside.add(uri);
            // One already running was sent without this, and finds nothing.
            this.inFlight.delete(uri);
        }
        return this.check(document);
    }

    /**
     * How a check of `text` is made: whole (`undefined`), within
     * `check.maxBytes`, or -- a long document's first check, with
     * `check.progressive` on -- a window at a time, the one in focus first.
     */
    private planOf(document: vscode.TextDocument, text: string): (ByteWindow | undefined)[] {
        // Whole bytes, within bounds whatever the settings file says.
        const maxBytes = Math.max(0, Math.floor(getSetting('check.maxBytes')) || 0);
        const bytes = utf8.encode(text).length;
        const bounded: ByteWindow | undefined = maxBytes > 0 && bytes > maxBytes ? { start: 0, end: maxBytes } : undefined;
        const width = Math.min(Math.max(Math.floor(getSetting('check.windowBytes')) || MIN_WINDOW_BYTES, MIN_WINDOW_BYTES), MAX_WINDOW_BYTES);
        if (!getSetting('check.progressive') || this.deps.results.checkedWhole.has(uriKey(document.uri)) || Math.min(bytes, bounded?.end ?? bytes) <= width) return [bounded];
        const focus = this.deps.focusOf?.(document) ?? 0;
        const focusByte = utf8.encode(text.slice(0, Math.max(0, Math.min(focus, text.length)))).length;
        return windowsFor(bytes, width, focusByte, maxBytes);
    }

    /** The check itself, once {@link check} has decided one is needed. */
    private async run(
        document: vscode.TextDocument,
        client: CoreTransport,
        textContent: string,
        /** What other checkers found in `textContent`. */
        foreign: readonly ForeignFinding[],
        /** The document version `textContent` was read at. */
        version: number,
        readMs: number,
        /** This check's place in {@link latest}. */
        generation: number,
    ): Promise<number> {
        const { log, results, inspectorLog } = this.deps;
        const shortName = basename(document.fileName);
        log.debug('checkDocument', { file: document.fileName, lang: document.languageId });
        inspectorLog.push('info', 'checkDocument', `Checking ${shortName} (${document.languageId})`);

        const plan = this.planOf(document, textContent);
        if (plan.length > 1) inspectorLog.push('info', 'checkDocument', `Checking ${shortName} in ${plan.length} windows`);
        // Each window's answer is every finding of its ranges: the
        // document's are the answers so far, put together.
        const collected = new WindowedFindings<ExtendedDiagnostic>();
        // Sent whole with every window: the core keeps those in the ranges it owns.
        const foreignWire = foreignToWire(foreign, textContent);
        let found = -1;
        for (const window of plan) {
            const step = await this.checkOnce(document, client, textContent, foreignWire, version, readMs, generation, window, collected);
            found = step.found;
            // Superseded by an edit, failed, or cut off: what landed stays
            // shown, and the document is not taken as checked whole.
            if (!step.landed) return found;
            // The core checked everything (it is older than windows): done.
            if (step.whole) break;
        }
        results.checkedWhole.add(uriKey(document.uri));
        return found;
    }

    /**
     * One request: the whole text, or one window of it, merged into
     * `collected` and published as the findings so far at `version`.
     * `landed` says whether an answer was put on screen.
     */
    private async checkOnce(
        document: vscode.TextDocument,
        client: CoreTransport,
        textContent: string,
        foreign: languagecheck.ForeignFinding.$Properties[],
        version: number,
        readMs: number,
        generation: number,
        window: ByteWindow | undefined,
        collected: WindowedFindings<ExtendedDiagnostic>,
    ): Promise<{ found: number; landed: boolean; whole?: boolean }> {
        const { store, suppression, results, statusBars, inspectorLog, observer } = this.deps;
        const shortName = basename(document.fileName);
        // Wait for a concurrency slot so we don't flood the server
        await this.slots.acquire();
        if (this.latest.get(uriKey(document.uri)) !== generation) {
            // Superseded while queued: its answer would be dropped anyway, and
            // asking for it holds the core from the check that replaced it.
            this.slots.release();
            inspectorLog.push('debug', 'checkDocument', `Skipping a superseded check of ${shortName}`);
            return { found: -1, landed: false };
        }
        // Asked here, after the wait for a slot: the core may have died during it.
        if (this.deps.core.starting) {
            this.slots.release();
            inspectorLog.push('debug', 'checkDocument', `Holding the check of ${shortName} until the core is initialized`);
            this.cutOff.add(uriKey(document.uri));
            return { found: -1, landed: false };
        }
        statusBars.setChecking(true);
        const timings: { name: string; durationMs: number }[] = [];

        try {
            const t0 = performance.now();
            timings.push({ name: 'Read document', durationMs: readMs });

            const t1 = performance.now();
            inspectorLog.push('debug', 'checkDocument', `Sending CheckProse RPC (${textContent.length} chars)`);
            const response = await client.sendRequest({
                checkProse: {
                    text: textContent,
                    languageId: checkedLanguageId(document),
                    filePath: document.uri.fsPath,
                    ...(window !== undefined && { window: { startByte: window.start, endByte: window.end } }),
                    ...(foreign.length > 0 && { foreign }),
                    ...(results.excludeSetAside.has(uriKey(document.uri)) && { setExcludeAside: true }),
                }
            });
            const rpcMs = performance.now() - t1;
            timings.push({ name: 'Core RPC (checkProse)', durationMs: rpcMs });
            inspectorLog.push('info', 'checkDocument', `RPC response received`, { durationMs: rpcMs });

            if (response.checkProse && this.latest.get(uriKey(document.uri)) !== generation) {
                // A newer check of this document has started since; its
                // answer is the one to show, whenever it arrives.
                inspectorLog.push('debug', 'checkDocument', `Dropping a superseded result for ${shortName}`);
                return { found: response.checkProse.diagnostics?.length ?? 0, landed: false };
            }
            if (response.checkProse) {
                this.crashes.delete(uriKey(document.uri));
                const t2 = performance.now();
                // Core returns UTF-8 byte offsets; positionAt expects char offsets.
                const byteToChar = byteToCharConverter(textContent);
                // Positions in the text that was checked, not the live document.
                const positions = positionsIn(textContent);
                const extendedDiagnostics: ExtendedDiagnostic[] = response.checkProse.diagnostics!.map(
                    d => toDiagnostic(d, positions, byteToChar));
                const inspectorRanges = toInspectorRanges(
                    response.checkProse.extraction?.proseRanges ?? [], textContent, byteToChar);
                keepFoundText(extendedDiagnostics, inspectorRanges, textContent, byteToChar);
                timings.push({ name: 'Map diagnostics', durationMs: performance.now() - t2 });

                // Filter out diagnostics for suppressed words / deactivated rules
                if (suppression.words.size > 0 || suppression.rules.size > 0) {
                    const filtered = extendedDiagnostics.filter(d => {
                        const ruleId = ruleIdOf(d, '');
                        if (suppression.rules.size > 0 && ruleId && suppression.rules.has(ruleId)) return false;
                        if (d.word !== undefined && suppression.words.has(d.word.toLowerCase())) return false;
                        return true;
                    });
                    extendedDiagnostics.length = 0;
                    extendedDiagnostics.push(...filtered);
                }
                // A core older than windows ignores one and checks the whole
                // text, and does not echo it: then this answer is all of it,
                // not one window's to add to the others (each would repeat it).
                const whole = window === undefined || response.checkProse.window == null;
                if (whole && window !== undefined) {
                    inspectorLog.push('warn', 'checkDocument', 'The core checked the whole text, not the window asked for: it is older than this extension');
                }
                const shown = whole ? extendedDiagnostics : collected.add(window, extendedDiagnostics);

                // Cached before the store notifies, because the notification
                // is what refreshes the inlay hints, and the language hints
                // are read from these ranges.
                results.extraction.set(uriKey(document.uri), {
                    prose: inspectorRanges,
                    languageId: document.languageId,
                    syntax: response.checkProse.extraction?.syntax ?? '',
                    maxRangeBytes: (response.checkProse.extraction?.maxRangeBytes as number) ?? 0,
                    version,
                });

                const rejectedBy = response.checkProse.rejectedBy ?? '';
                if (rejectedBy === '') results.rejectedBy.delete(uriKey(document.uri));
                else results.rejectedBy.set(uriKey(document.uri), rejectedBy);

                const t3 = performance.now();
                results.servedFromCache = response.checkProse.servedFromCache === true;
                store.publishCheck(document.uri, shown, version);
                store.notify();
                timings.push({ name: 'Update UI', durationMs: performance.now() - t3 });

                statusBars.updateInsights(vscode.window.activeTextEditor);
                observer.diagnosticsPublished(shown);

                results.names.set(uriKey(document.uri), toNameSpans(
                    response.checkProse.extraction?.names ?? [], textContent, positions, byteToChar));

                // Store timings and check info for inspector
                results.timings = timings;
                const totalProseBytes = inspectorRanges.reduce((sum, r) => sum + (r.endByte - r.startByte), 0);
                results.info = {
                    fileName: basename(document.uri.fsPath),
                    fileSize: new TextEncoder().encode(textContent).length,
                    languageId: document.languageId,
                    proseRangeCount: inspectorRanges.length,
                    totalProseBytes,
                    diagnosticCount: shown.length,
                    englishEngine: 'multi', // All enabled engines run concurrently
                };
                observer.checkRecorded(document, timings);

                // Process engine health from response
                const protoHealth = response.checkProse.engineHealth ?? [];
                if (protoHealth.length > 0) {
                    results.engineHealth = protoHealth.map(h => ({
                        name: h.name as string,
                        status: (h.status as string) as 'ok' | 'degraded' | 'down',
                        consecutiveFailures: (h.consecutiveFailures as number) ?? 0,
                        lastError: (h.lastError as string) ?? '',
                        lastSuccessEpochMs: Number(h.lastSuccessEpochMs ?? 0),
                    }));
                    observer.healthUpdated();

                    // Update status bar with health indicator
                    statusBars.updateHealth();
                    await this.reportLanguageToolDown();
                }

                inspectorLog.push('info', 'checkDocument', `${shown.length} issues in ${shortName}`, { durationMs: performance.now() - t0 });
                return { found: shown.length, landed: true, whole };
            } else if (response.error) {
                inspectorLog.push('error', 'checkDocument', `Server error: ${response.error.message}`);
                vscode.window.showErrorMessage(vscode.l10n.t('Language Check Error: {0}', response.error.message ?? ''));
                return { found: -1, landed: false };
            }
        } catch (err) {
            this.checkFailed(err, document, textContent);
            return { found: -1, landed: false };
        } finally {
            this.slots.release();
            statusBars.setChecking(false);
        }

        // No answer and no error: the transport dropped it (the web's
        // background restarted), and asks again itself.
        return { found: 0, landed: false };
    }

    /**
     * What a check that threw leaves behind: a document to check again when the
     * core was stopped or died under it, and otherwise a report.
     */
    private checkFailed(err: unknown, document: vscode.TextDocument, text: string): void {
        const { log, inspectorLog } = this.deps;
        const uri = uriKey(document.uri);
        const crashed = err instanceof CoreCrashedError;
        if (err instanceof CoreStoppedError && (!crashed || this.firstCrash(uri, text))) {
            inspectorLog.push(crashed ? 'error' : 'info', 'checkDocument',
                `The core ${crashed ? 'crashed' : 'was stopped'} while checking ${basename(document.fileName)}`);
            this.cutOff.add(uri);
            return;
        }
        const errStr = String(err);
        log.error('checkDocument failed', { error: errStr, file: document.fileName });
        inspectorLog.push('error', 'checkDocument', errStr, { details: document.fileName });
        if (errStr.includes('timed out')) {
            log.warn('Request timed out — the core process may be busy or the LanguageTool server unresponsive');
        } else {
            vscode.window.showErrorMessage(vscode.l10n.t('Failed to communicate with language-check core: {0}', errStr));
        }
    }

    /**
     * Warn the first time LanguageTool is seen down, and not again until it has
     * been seen up. Awaited inside the check, as it always was: the slot is held
     * until the warning is answered.
     */
    private async reportLanguageToolDown(): Promise<void> {
        const ltHealth = this.deps.results.engineHealth.find(e => e.name === 'languagetool');
        if (ltHealth && ltHealth.status === 'down' && !this.ltDownNotificationShown) {
            this.ltDownNotificationShown = true;
            const hasDocker = this.deps.languageToolRestartable();
            const restart = vscode.l10n.t('Restart Docker');
            const inspect = vscode.l10n.t('Open Inspector');
            const dismiss = vscode.l10n.t('Dismiss');
            const actions = hasDocker ? [restart, inspect, dismiss] : [inspect, dismiss];
            const action = await vscode.window.showWarningMessage(
                vscode.l10n.t('LanguageTool engine is down: {0}', ltHealth.lastError),
                ...actions,
            );
            if (action === restart) {
                executeCommand(COMMANDS.restartLTDocker);
            } else if (action === inspect) {
                executeCommand(COMMANDS.openInspector);
            }
        } else if (ltHealth && ltHealth.status === 'ok') {
            this.ltDownNotificationShown = false;
        }
    }
}
