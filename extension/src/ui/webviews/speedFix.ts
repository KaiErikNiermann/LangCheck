/**
 * SpeedFix: a panel for going through a document's findings one at a time.
 */
import * as path from 'path';
import * as vscode from 'vscode';

import type { CheckResults } from '../../checking/results';
import { Debouncer } from '../../checking/scheduler';
import type { WorkspaceFileSource } from '../../checking/fileSource';
import { COMMANDS, executeCommand } from '../../commands/ids';
import { getSetting } from '../../config/settings';
import { isSpelling, isStillThere, ruleIdOf, type ExtendedDiagnostic, type DiagId } from '../../diagnostics/diagnostic';
import type { FixTarget } from '../../diagnostics/fixTarget';
import type { DiagnosticStore } from '../../diagnostics/store';
import { displayOriginalText, speedFixSuggestionLabel } from '../../shared/inlayLabels';
import { createBesidePanel, webviewHtml } from './html';
import type { SpeedFixDiagnostic, SpeedFixScope, WebviewToExtensionMessage } from './protocol';
import { findOpenDocument, uriKey, type UriKey } from '../../shared/documents';

/** What the panel's buttons do, which belongs to the diagnostic actions, not to the panel. */
export interface SpeedFixActions {
    applyFix(diagnosticId: DiagId, suggestion: string): Promise<void>;
    ignore(diagnosticId: DiagId): Promise<void>;
    check(document: vscode.TextDocument): Promise<number>;
}

/**
 * SpeedFix's buttons, wired to the diagnostic actions and the checker. Taken
 * as getters: those are built after the panel (they report to it), so they
 * are looked up when a button is pressed, not when the panel is made.
 */
export function speedFixActions(
    actions: () => Pick<SpeedFixActions, 'applyFix' | 'ignore'>,
    checker: () => Pick<SpeedFixActions, 'check'>,
): SpeedFixActions {
    return {
        applyFix: (diagnosticId, suggestion) => actions().applyFix(diagnosticId, suggestion),
        ignore: diagnosticId => actions().ignore(diagnosticId),
        check: document => checker().check(document),
    };
}

export interface SpeedFixDeps {
    readonly context: vscode.ExtensionContext;
    readonly store: DiagnosticStore;
    readonly fixTarget: FixTarget;
    readonly results: Pick<CheckResults, 'rejectedBy'>;
    readonly actions: SpeedFixActions;
    /** What workspace scope goes through. A web page cannot check its other files, and has none. */
    readonly files?: SpeedFixFiles;
}

export interface SpeedFixFiles extends WorkspaceFileSource {
    check(files: readonly vscode.Uri[]): Thenable<unknown>;
}

/** How long files that come and go are gathered into one listing, which walks the workspace. */
const FILES_DELAY_MS = 500;

/** Build the SpeedFix webview payload for one diagnostic, precomputing the
 *  display labels so all formatting lives in `inlayLabels`. */
function toSpeedFixDiagnostic(
    d: ExtendedDiagnostic,
    id: DiagId,
    document: vscode.TextDocument,
    fileName: string,
): SpeedFixDiagnostic {
    // After an unsaved edit the range can hold other text, or be past the end.
    // The panel then shows the finding as it was found, and acting on it
    // re-checks (DiagnosticStore.resolve).
    const text = d.found ?? document.getText(d.range);
    const { line: at } = d.range.start;
    const line = isStillThere(document, d) && at < document.lineCount ? document.lineAt(at).text : text;
    const suggestions = d.suggestions || [];
    return {
        id,
        message: d.message,
        suggestions,
        suggestionLabels: suggestions.map(s => speedFixSuggestionLabel(text, s)),
        text,
        displayText: displayOriginalText(text),
        context: line.trim(),
        ruleId: ruleIdOf(d, 'unknown'),
        spelling: isSpelling(d),
        fileName,
        lineNumber: d.range.start.line + 1,
    };
}

export class SpeedFixPanel {
    private panel: vscode.WebviewPanel | null = null;
    /**
     * What listens to the open panel, disposed when it closes. Not the
     * extension's subscriptions: those live as long as the extension, and
     * kept every closed panel's listeners (and what they hold) alive.
     */
    private panelListeners: vscode.Disposable[] = [];
    /** File or workspace: whether finishing one document moves on to the next. */
    private scope: SpeedFixScope = 'file';
    /** The files the config selects, as last listed in workspace scope. */
    private selected: readonly vscode.Uri[] = [];
    /** Counts the listings, so that a slow one does not replace a later one. */
    private listing = 0;
    private readonly debouncer = new Debouncer();
    /** Whether the files not checked yet are being checked. */
    private checkingRest = false;
    /** Whether the next file is being opened, which findings that land meanwhile must not do again. */
    private advancing = false;

    constructor(private readonly deps: SpeedFixDeps) {}

    /** Show the panel, creating it on first use. */
    open(): void {
        // Capture the active editor before creating the panel, since the
        // webview will steal focus and make activeTextEditor undefined.
        const originEditor = vscode.window.activeTextEditor;

        if (this.panel) {
            this.panel.reveal();
            this.update();
            return;
        }

        this.panel = createBesidePanel(this.deps.context.extensionPath, 'speedFix', 'SpeedFix', ['dist', 'out']);

        this.panel.webview.html = webviewHtml(this.panel.webview, this.deps.context.extensionPath, { script: 'index', title: 'SpeedFix' });

        this.panelListeners.push(this.panel.webview.onDidReceiveMessage(async (message: WebviewToExtensionMessage) => {
            switch (message.type) {
                case 'ready': {
                    const hpm = getSetting('performance.highPerformanceMode');
                    this.panel?.webview.postMessage({ type: 'setLowResource', payload: hpm });
                    this.panel?.webview.postMessage({ type: 'setScope', payload: this.scope });
                    // Track which file SpeedFix is targeting
                    const targetEditor = originEditor ?? vscode.window.activeTextEditor;
                    this.deps.fixTarget.uri = targetEditor ? uriKey(targetEditor.document.uri) : null;
                    this.updateFiles();
                    // If we already have diagnostics, send them immediately
                    this.update();
                    // If no diagnostics exist yet, auto-run a check using the
                    // editor captured before the panel stole focus.
                    const editorForCheck = originEditor ?? vscode.window.activeTextEditor;
                    if (editorForCheck && !this.deps.store.has(uriKey(editorForCheck.document.uri))) {
                        this.sendLoading(true);
                        this.deps.actions.check(editorForCheck.document).then(() => {
                            this.sendLoading(false);
                        });
                    }
                    break;
                }
                case 'applyFix':
                    await this.showHidden();
                    await this.deps.actions.applyFix(message.payload.diagnosticId, message.payload.suggestion);
                    break;
                case 'ignore':
                    await this.showHidden();
                    await this.deps.actions.ignore(message.payload.diagnosticId);
                    this.reveal();
                    break;
                case 'addDictionary':
                    await executeCommand(COMMANDS.addToDictionary, message.payload.word);
                    this.reveal();
                    break;
                case 'goToLocation': {
                    await this.showHidden();
                    const editor = this.deps.fixTarget.findEditor();
                    if (!editor) break;
                    // Only a finding still where it was found: an older range selects other text.
                    const diag = this.deps.store.resolve(message.payload.diagnosticId, editor.document)?.diagnostic;
                    if (diag) {
                        editor.selection = new vscode.Selection(diag.range.start, diag.range.end);
                        editor.revealRange(diag.range, vscode.TextEditorRevealType.InCenter);
                    }
                    break;
                }
                case 'skip':
                case 'prev':
                case 'next':
                    // Navigation is handled client-side in the webview
                    break;
                case 'refresh': {
                    const editor = this.deps.fixTarget.findEditor() ?? vscode.window.activeTextEditor;
                    if (editor) {
                        this.sendLoading(true);
                        await this.deps.actions.check(editor.document);
                        this.sendLoading(false);
                    }
                    break;
                }
                case 'setScope':
                    this.scope = message.payload;
                    this.update();
                    if (this.scope === 'workspace') await this.checkRest();
                    break;
                case 'checkRest':
                    await this.checkRest();
                    break;
                case 'close':
                    this.panel?.dispose();
                    break;
            }
        }));

        if (this.deps.files) this.panelListeners.push(this.deps.files.watch(() => this.updateFiles()));
        this.panelListeners.push(vscode.window.onDidChangeActiveTextEditor(editor => this.follow(editor)));

        // Ends with the panel, so it needs no disposing of its own.
        this.panel.onDidDispose(() => {
            this.panel = null;
            this.deps.fixTarget.uri = null;
            this.debouncer.cancelAll();
            for (const listener of this.panelListeners) listener.dispose();
            this.panelListeners = [];
        });
    }

    /**
     * Go on with the file the user switched to.
     *
     * Not in workspace scope when it has no findings: the panel would leave it
     * at once for the next file that has some.
     */
    private follow(editor: vscode.TextEditor | undefined): void {
        if (!editor) return;
        const uri = uriKey(editor.document.uri);
        const findings = this.deps.store.get(uri);
        if (this.scope === 'workspace' && !findings?.length) return;
        this.deps.fixTarget.uri = uri;
        // One that was not checked yet is shown when its check lands.
        if (findings) this.update();
    }

    /** List the files again, soon: some came or went, or the config selects others. */
    updateFiles(): void {
        if (!this.panel || this.scope !== 'workspace') return;
        this.debouncer.schedule('files', FILES_DELAY_MS, () => {
            void this.listFiles().then(() => this.sendWorkspaceProgress());
        });
    }

    private async listFiles(): Promise<void> {
        const listing = ++this.listing;
        let selected: readonly vscode.Uri[] = [];
        try {
            const files = await this.deps.files?.list();
            if (files?.sorted) selected = files.selected;
        } catch {
            // The core went away. Its successor has the files listed again.
        }
        if (listing === this.listing) this.selected = selected;
    }

    /** The files the config selects that were not checked since it was last read. */
    private unchecked(): vscode.Uri[] {
        return this.selected.filter(uri => !this.deps.store.has(uriKey(uri)));
    }

    /**
     * Check the files of the workspace that were not checked yet: only those
     * with findings in the store are gone through.
     */
    private async checkRest(): Promise<void> {
        if (!this.deps.files || this.checkingRest) return;
        this.checkingRest = true;
        this.sendLoading(true);
        try {
            await this.listFiles();
            this.sendWorkspaceProgress();
            const files = this.unchecked();
            if (files.length > 0) await this.deps.files.check(files);
        } finally {
            this.checkingRest = false;
            this.sendLoading(false);
            this.sendWorkspaceProgress();
        }
    }

    sendLoading(loading: boolean): void {
        this.panel?.webview.postMessage({ type: 'loading', payload: loading });
    }

    /**
     * Bring the panel back to the front with the keyboard, so the user can carry on.
     *
     * In the group it is in: `Beside` is beside the active group, which is the
     * panel's own after a key pressed in it, and moved it one further each time.
     * Not when it has the keyboard: taking it again loses a key pressed meanwhile.
     */
    reveal(): void {
        if (!this.panel?.active) this.panel?.reveal();
    }

    update(): void {
        if (!this.panel) return;
        const hidden = this.hidden();
        if (hidden) {
            this.showFindings(hidden, this.deps.store.get(uriKey(hidden.uri)) ?? []);
            return;
        }
        const editor = this.deps.fixTarget.findEditor() ?? vscode.window.activeTextEditor;

        if (editor) {
            const diagnostics = this.deps.store.get(uriKey(editor.document.uri));
            if (diagnostics && diagnostics.length > 0) {
                this.showFindings(editor.document, diagnostics);
                return;
            }
        }

        // Current file has no diagnostics — try workspace advance
        if (this.scope === 'workspace') {
            const currentUri = editor ? uriKey(editor.document.uri) : undefined;
            this.advance(currentUri);
            return;
        }

        this.showFindings(undefined, [], editor && this.deps.results.rejectedBy.get(uriKey(editor.document.uri)));
    }

    /**
     * In workspace scope, the document the panel is on when it has findings left
     * and the user has gone to one without any ({@link follow}). A check that lands
     * then must not take them away from it.
     */
    private hidden(): vscode.TextDocument | undefined {
        const { uri } = this.deps.fixTarget;
        if (this.scope !== 'workspace' || uri === null || !this.deps.store.get(uri)?.length) return undefined;
        if (vscode.window.visibleTextEditors.some(editor => uriKey(editor.document.uri) === uri)) return undefined;
        return findOpenDocument(uri);
    }

    /** Bring that document up before acting on a finding in it. */
    private async showHidden(): Promise<void> {
        const document = this.hidden();
        if (document) await this.show(uriKey(document.uri));
    }

    /**
     * Send the panel the findings of `document`, which its fixes are then applied to.
     * Without any, `rejectedBy` says which config key leaves the file out.
     */
    private showFindings(document: vscode.TextDocument | undefined, findings: readonly ExtendedDiagnostic[], rejectedBy?: string): void {
        let payload: SpeedFixDiagnostic[] = [];
        if (document) {
            const uri = uriKey(document.uri);
            this.deps.fixTarget.uri = uri;
            const fileName = path.basename(document.uri.fsPath);
            payload = findings.map((d, i) => toSpeedFixDiagnostic(d, this.deps.store.idOf(uri, i), document, fileName));
        }
        // The findings last: without any, the panel says what the others tell it.
        this.sendWorkspaceProgress();
        this.panel?.webview.postMessage({ type: 'setRejectedBy', payload: rejectedBy ?? null });
        this.panel?.webview.postMessage({ type: 'setDiagnostics', payload });
    }

    /** In workspace mode, find and open the next file that has diagnostics. */
    private async advance(currentUri?: string): Promise<void> {
        if (this.advancing) return;
        this.advancing = true;
        try {
            for (const [uri, found] of [...this.deps.store]) {
                if (uri === currentUri || found.length === 0) continue;
                const document = await this.show(uri);
                // What was found may be out of date by now, and the panel closed.
                const findings = this.deps.store.get(uri);
                if (!document || !findings?.length) continue;
                this.showFindings(document, findings);
                this.reveal();
                // A fix is refused until the findings are known to be of this text.
                if (!this.deps.store.isCurrent(document)) void this.deps.actions.check(document);
                return;
            }
        } finally {
            this.advancing = false;
        }

        // No more files with diagnostics — all done across workspace
        this.showFindings(undefined, []);
    }

    /**
     * Open `uri` in the first group. Nothing when it cannot be: it may be gone since its check.
     *
     * The keyboard stays where it is, or the next key pressed in the panel would
     * be typed into the document.
     */
    private async show(uri: UriKey): Promise<vscode.TextDocument | undefined> {
        try {
            const document = await vscode.workspace.openTextDocument(vscode.Uri.parse(uri));
            await vscode.window.showTextDocument(document, vscode.ViewColumn.One, true);
            return document;
        } catch {
            return undefined;
        }
    }

    private sendWorkspaceProgress(): void {
        if (!this.panel || this.scope !== 'workspace') return;
        let filesWithIssues = 0;
        for (const [, diags] of this.deps.store) {
            if (diags.length > 0) filesWithIssues++;
        }
        this.panel.webview.postMessage({
            type: 'setWorkspaceProgress',
            payload: { filesWithIssues, unchecked: this.unchecked().length, checking: this.checkingRest },
        });
    }
}
