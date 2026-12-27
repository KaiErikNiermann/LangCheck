/**
 * Bringing what is on screen in line with a changed configuration.
 */
import * as vscode from 'vscode';

import type { CoreService } from '../core/coreService';
import { silencedBy } from '../config/rules';
import { ruleIdOf } from '../diagnostics/diagnostic';
import type { DiagnosticStore } from '../diagnostics/store';
import type { Logger } from '../shared/logger';
import type { StatusBars } from '../ui/statusBars';
import type { InspectorPanel } from '../ui/webviews/inspector';
import type { WordsPanel } from '../ui/webviews/words';
import type { Checker } from './checker';
import type { CheckResults } from './results';

export interface ReloadDeps {
    readonly log: Logger;
    readonly core: CoreService;
    readonly store: DiagnosticStore;
    readonly results: CheckResults;
    readonly statusBars: StatusBars;
    readonly inspector: InspectorPanel;
    readonly words: WordsPanel;
    readonly checker: Checker;
    readonly isCheckable: (document: vscode.TextDocument) => boolean;
}

/**
 * A config change rebuilds the client and clears the caches. It must not
 * clear which packs the user refused: that is their standing answer, not
 * state derived from the config.
 */
export class Reloader {
    /** The reload in progress, if any. */
    private running: Promise<void> | null = null;
    /** The one reload queued behind it, shared by everyone who asked meanwhile. */
    private queued: Promise<void> | null = null;

    constructor(private readonly deps: ReloadDeps) {}

    /**
     * Re-initialize the server, clear stale diagnostics, and recheck open documents.
     *
     * One at a time. Two config writes in quick succession used to start two
     * reloads at once, each clearing the store and re-checking around the
     * other. A request that arrives during a reload queues exactly one more,
     * which starts after it and so reads the newest config; any further
     * requests join that queued one, since it already answers them.
     */
    reinitializeAndRecheck(): Promise<void> {
        if (!this.running) {
            this.running = this.reload().finally(() => { this.running = null; });
            return this.running;
        }
        // Whether the running reload succeeded or not, the queued one runs.
        this.queued ??= this.running.catch(() => undefined).then(() => {
            this.queued = null;
            return this.reinitializeAndRecheck();
        });
        return this.queued;
    }

    private async reload(): Promise<void> {
        this.deps.log.info('Reinitializing and rechecking');
        await this.deps.core.initialize();
        this.deps.checker.invalidate();
        this.deps.store.clear();
        // With nothing open there is no check to follow that would update it.
        this.deps.words.update();
        // The inspector reports which language each range was checked in. Under
        // a new config that answer may have changed, and showing the old one is
        // worse than showing none, so it goes until the re-check replaces it.
        this.deps.results.clearDocuments();
        await this.deps.inspector.update();
        // include, exclude and file_types may be what changed.
        await this.deps.inspector.refreshConfigScope();
        const editors = vscode.window.visibleTextEditors.filter(e => this.deps.isCheckable(e.document));
        this.deps.log.debug('Rechecking visible editors', { count: editors.length });
        for (const editor of editors) {
            this.deps.checker.check(editor.document);
        }
    }

    /**
     * `reinitializeAndRecheck` behind a notification titled `title`.
     *
     * For a reload the user asked for: the notification stays up until the
     * core is back and the re-checks are queued, rather than announcing a
     * reload that may still be running when a fire-and-forget message fades.
     * Awaited, so a failure reaches the caller instead of an unhandled
     * rejection.
     */
    async reinitializeWithProgress(title: string): Promise<void> {
        await vscode.window.withProgress(
            { location: vscode.ProgressLocation.Notification, title, cancellable: false },
            () => this.reinitializeAndRecheck(),
        );
    }

    /**
     * Apply a config change that can only remove diagnostics.
     *
     * Silencing a rule is applied by the core after the engines have run, so
     * checking again produces the same findings and drops one more of them.
     * The answer is already on screen; all that is needed is the same filter
     * the core would apply, and the core told about the new config so the
     * next check it runs for any other reason agrees.
     *
     * Re-checking instead is not merely slower. `reinitializeAndRecheck`
     * clears every diagnostic first, so the whole file goes blank and fills
     * back in -- for a rule the user silenced precisely because they did not
     * want to look at it.
     */
    async applySilencedRules(newlyOff: ReadonlySet<string>): Promise<void> {
        this.deps.log.info('Config silenced rules, filtering in place', { rules: [...newlyOff] });
        for (const [uri, diagnostics] of this.deps.store) {
            const remaining = diagnostics.filter(
                d => !silencedBy(newlyOff, ruleIdOf(d, undefined), d.unifiedId),
            );
            if (remaining.length === diagnostics.length) continue;
            this.deps.store.write(uri, vscode.Uri.parse(uri), remaining);
        }
        this.deps.store.notify();
        this.deps.statusBars.updateInsights(vscode.window.activeTextEditor);
        // Last, and without clearing anything: the core needs the new config
        // for whatever it is asked next, but nothing on screen depends on it.
        await this.deps.core.initialize();
    }
}
