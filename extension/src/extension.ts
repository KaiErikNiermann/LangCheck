/**
 * The composition root: build the extension's parts in dependency order, wire
 * them together, and register everything with VS Code.
 *
 * The order of the statements below is load-bearing, and is pinned by
 * `test/activationOrder.test.ts`. VS Code dispatches listeners in the order
 * they were registered, the core boots on a microtask that expects the
 * triggers to exist by the first `await`, and the two `await`s here are the
 * only points where activation yields.
 */
import * as vscode from 'vscode';

import { apiCheckDocument, createAPI } from './api';
import { Checker } from './checking/checker';
import { registerDeletedFiles } from './checking/deletedFiles';
import { LanguageToolRecovery } from './checking/languageToolRecovery';
import { Reloader } from './checking/reload';
import { CheckTriggers } from './checking/triggers';
import { watchWorkspaceFiles, workspaceFiles } from './checking/workspaceFiles';
import { registerCommands } from './commands';
import { COMMANDS, executeCommand, registerCommand } from './commands/ids';
import { ConfigStatusView } from './config/gutter';
import { ConfigWatchers } from './config/watchers';
import { bootstrapCore } from './core/binary';
import { CoreService } from './core/coreService';
import { Packs } from './core/packs';
import { detectEngineInfo } from './core/engineInfo';
import { hasDockerCompose } from './core/languagetool';
import { DiagnosticActions } from './diagnostics/actions';
import { addWords } from './diagnostics/dictionary';
import { registerCodeActions } from './providers/codeActions';
import { registerInlayHints } from './providers/inlayHints';
import { registerLanguageHints } from './providers/languageHints';
import { registerWordFormHints } from './providers/wordFormHints';
import { registerInlineCompletions } from './providers/inlineCompletions';
import { WordListMarks } from './diagnostics/wordLists';
import { createServices } from './services';
import { uriKey } from './shared/documents';
import { Logger } from './shared/logger';
import { TraceLogger } from './shared/trace';
import { registerOnboarding, warnAboutOtherCopies } from './ui/onboarding';
import { InspectorPanel } from './ui/webviews/inspector';
import { SpeedFixPanel, speedFixActions } from './ui/webviews/speedFix';
import { WordsPanel } from './ui/webviews/words';

/** What deactivate() has to stop: set once activation has built it. */
const deactivateHooks: { current?: { core: CoreService; triggers: CheckTriggers } } = {};

export async function activate(context: vscode.ExtensionContext) {
    const isDev = context.extensionMode === vscode.ExtensionMode.Development;
    const log = new Logger(isDev);
    context.subscriptions.push({ dispose: () => log.dispose() });

    const services = createServices();
    const { store, suppression, results, statusBars, configState, inspectorLog, inlayHintEmitter, inlayHintSwitch, fixTarget } = services;

    // Parts that call each other do so through these closures, which only
    // run once activation has built everything they name.
    // A panel checks whatever editor it was opened over, which can be a file
    // of any kind: the core would read one it has no grammar for as Markdown.
    const checkFromPanel = (document: vscode.TextDocument): Promise<number> =>
        isCheckable(document) ? checker.check(document) : Promise.resolve(0);
    const files = { list: () => workspaceFiles(core), watch: watchWorkspaceFiles };
    const speedFix: SpeedFixPanel = new SpeedFixPanel({
        context, store, results, fixTarget,
        files: {
            ...files,
            check: uris => executeCommand(COMMANDS.checkFiles, uris.map(uri => vscode.workspace.asRelativePath(uri))),
        },
        actions: speedFixActions(() => actions, () => ({ check: checkFromPanel })),
    });
    // What every diagnostics change refreshes, in this order.
    store.onChange(() => inlayHintEmitter.fire());
    const words = new WordsPanel({
        context, store,
        configText: () => configState.seen.state === 'present' ? configState.seen.text : '',
        files,
        addWords: added => addWords(
            { core, store, suppression, checker }, added, vscode.window.visibleTextEditors.map(e => e.document).filter(d => isCheckable(d))),
    });
    store.onChange(() => speedFix.update());
    store.onChange(() => words.update());
    const inspector = new InspectorPanel({
        context, store, results, fixTarget, inspectorLog,
        check: checkFromPanel,
        listConfigFiles: async () => {
            const listing = await core.listConfigFiles();
            return listing && { listing };
        },
        environment: { hasDockerCompose, detectEngineInfo },
    });
    log.info('Language Check extension activated', { mode: isDev ? 'dev' : 'prod' });
    registerOnboarding(context);
    warnAboutOtherCopies(context, log);

    const traceLogger = new TraceLogger();
    context.subscriptions.push({ dispose: () => traceLogger.dispose() });
    const wordListMarks = new WordListMarks();
    context.subscriptions.push(wordListMarks);
    const core = new CoreService(context, log, inspectorLog, statusBars, traceLogger, {
        booted: () => {
            triggers.checkVisibleUnchecked();
            // Asked for while the core was starting, and held until now.
            triggers.checkCutOff();
            // The core is what answers a probe, so every config on screen is
            // stale until it is up -- and stale again after a restart, which is
            // why this is here rather than only at activation.
            configStatusView.refresh();
        },
        replaced: () => {
            triggers.recheckAfterReplacement();
            configStatusView.refresh();
        },
        wordListProblems: problems => wordListMarks.show(problems),
        initialized: () => {
            inlayHintEmitter.fire();
            // Also after the config changed, which may select other files.
            words.updateFiles();
            speedFix.updateFiles();
        },
    });
    const checker = new Checker({
        core, log, store, suppression, results, statusBars, inspectorLog,
        languageToolRestartable: hasDockerCompose,
        // A progressive check starts where the user is: the cursor while it
        // is in view, else the top of the view.
        focusOf: document => {
            const editor = vscode.window.visibleTextEditors.find(e => e.document === document);
            if (!editor) return undefined;
            const cursor = editor.selection.active;
            const seen = editor.visibleRanges;
            const at = seen.length === 0 || seen.some(r => r.contains(cursor)) ? cursor : seen[0]!.start;
            return document.offsetAt(at);
        },
        observer: {
            checkRecorded: (document, timings) => inspector.checkRecorded(document, timings),
            healthUpdated: () => {
                inspector.healthUpdated();
                recovery.healthUpdated();
            },
            diagnosticsPublished: diagnostics => void packs.offer(diagnostics),
        },
    });
    const actions: DiagnosticActions = new DiagnosticActions({ core, checker, log, inspectorLog, store, fixTarget, speedFix });
    const packs = new Packs({ context, core, configState, log, inspectorLog, reload: async () => {
        await reloader.reinitializeAndRecheck();
        // The config may name the language that now has its dictionary.
        configStatusView.refresh();
    } });
    const triggers = new CheckTriggers({ core, store, results, checker, configState, inspector });
    deactivateHooks.current = { core, triggers };

    const configStatusView = new ConfigStatusView(
        context.extensionUri,
        (text, filePath, format) => core.probeConfig(text, filePath, format),
        log,
    );
    configStatusView.activate();
    context.subscriptions.push(configStatusView);

    /**
     * The model behind the gutter marks, for the end-to-end tests.
     *
     * VS Code's decoration API is write-only -- nothing can read back what an
     * extension drew -- so a test that wants to know which icon is on which
     * line has to be handed the state the extension pushed. This is that
     * state, at the last point the extension controls.
     */
    context.subscriptions.push(registerCommand(COMMANDS.configStatus,
        (uri?: string) => uri === undefined
            ? configStatusView.allSnapshots()
            : configStatusView.snapshot(uri),
    ));

    const downloading = bootstrapCore(context, log, () => core.boot());
    if (downloading) await downloading;

    // Status bars: spell-check language, and prose insights (word count, reading level)
    statusBars.create(context.subscriptions);
    // Update insights when active editor changes
    context.subscriptions.push(vscode.window.onDidChangeActiveTextEditor(editor => statusBars.updateInsights(editor)));

    const isCheckable = (document: vscode.TextDocument) => triggers.isCheckable(document);
    const recovery = new LanguageToolRecovery({
        log, results,
        probe: () => core.probeConfig('', '', ''),
        recheck: () => triggers.recheckVisible(),
    });
    context.subscriptions.push(recovery);
    const reloader = new Reloader({ log, core, store, results, statusBars, inspector, words, checker, isCheckable });

    registerInlayHints(context.subscriptions, { store, configState, log, emitter: inlayHintEmitter, hintSwitch: inlayHintSwitch });
    registerLanguageHints(context.subscriptions, { results, configStatus: configStatusView, emitter: inlayHintEmitter, hintSwitch: inlayHintSwitch });
    registerWordFormHints(context.subscriptions, { core, configState, log, emitter: inlayHintEmitter, hintSwitch: inlayHintSwitch });
    registerInlineCompletions(context.subscriptions, { store });
    registerCodeActions(context.subscriptions, { store });
    registerCommands(context.subscriptions, {
        ...services, context, log, isDev, core, checker, actions, speedFix, inspector, words, packs, reloader,
    });

    // Update inspector when active editor changes
    context.subscriptions.push(vscode.window.onDidChangeActiveTextEditor(async () => {
        await inspector.update();
    }));
    triggers.register(context.subscriptions);
    context.subscriptions.push(vscode.workspace.onDidCloseTextDocument(document => results.forget(uriKey(document.uri))));
    registerDeletedFiles(context.subscriptions, { results, store });
    await new ConfigWatchers({
        log, core, store, checker, statusBars, configState, inlayHintEmitter, reloader, configStatusView, isCheckable,
    }).start(context.subscriptions);

    // Listen for diagnostic changes to keep SpeedFix in sync
    context.subscriptions.push(vscode.languages.onDidChangeDiagnostics(() => {
        speedFix.update();
    }));

    context.subscriptions.push(store);
    context.subscriptions.push(inlayHintEmitter);

    // Expose public API for other extensions
    return createAPI(
        () => core.client,
        uri => apiCheckDocument(core, uri),
        context.extension.packageJSON.version ?? '0.0.0',
    );
}

export function deactivate() {
    // Clean up debounce timers
    deactivateHooks.current?.triggers.debouncer.cancelAll();

    deactivateHooks.current?.core.stop();
}
