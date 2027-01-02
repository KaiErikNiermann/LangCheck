/**
 * The diagnostics on screen, kept twice on purpose.
 *
 * VS Code's `DiagnosticCollection` is what draws the squiggles, but it only
 * holds plain `vscode.Diagnostic`s. Every feature that acts on a finding
 * (quick fixes, hints, SpeedFix, the Inspector) needs the suggestions, byte
 * offsets and rule metadata the core sent, so the same list is kept here by
 * URI string alongside it. The two are always written together.
 */
import * as vscode from 'vscode';

import { uriKey, type UriKey } from '../shared/documents';
import { diagId, parseDiagId, type DiagId, type ExtendedDiagnostic } from './diagnostic';

/** A finding an action may act on: see {@link DiagnosticStore.resolve}. */
export interface ResolvedDiagnostic {
    readonly diagnostic: ExtendedDiagnostic;
    readonly index: number;
    /** The whole list it is in, for an optimistic removal. */
    readonly diagnostics: ExtendedDiagnostic[];
    /** That list's generation: an optimistic write replaces it only while it is still the store's ({@link DiagnosticStore.holds}). */
    readonly generation: number;
}

/**
 * Whether two lists hold the same findings in the same places, field by field.
 * Spread first: VS Code's Diagnostic has a `toJSON` that leaves out our fields.
 */
function sameFindings(before: readonly ExtendedDiagnostic[] | undefined, after: readonly ExtendedDiagnostic[]): boolean {
    const fields = (list: readonly ExtendedDiagnostic[]) =>
        JSON.stringify(list.map(d => Object.entries({ ...d }).sort(([a], [b]) => a.localeCompare(b))));
    return before?.length === after.length && fields(before) === fields(after);
}

/** How many lists back an id is still followed: keys pressed ahead of the actions before them. */
const FOLLOWED_LISTS = 8;

/** A list moved over the caller's own edit (rebase.ts). */
export interface MovedList {
    /** The version of the document the list describes. */
    readonly version: number;
    /** What each finding was before it moved, in the list this replaces. */
    readonly from: readonly ExtendedDiagnostic[];
}

export class DiagnosticStore implements vscode.Disposable, Iterable<[UriKey, ExtendedDiagnostic[]]> {
    private readonly collection = vscode.languages.createDiagnosticCollection('language-check');
    private readonly byUri = new Map<UriKey, ExtendedDiagnostic[]>();
    private readonly listeners: (() => void)[] = [];
    /** Which list each document has now; bumped on every write that changes it, never reused. */
    private readonly generations = new Map<UriKey, number>();
    private lastGeneration = 0;
    /**
     * The lists before the current one, by generation: where each finding is now.
     * Kept over what an action removes or moves, not over a check that finds
     * something else.
     */
    private readonly earlier = new Map<UriKey, Map<number, (ExtendedDiagnostic | undefined)[]>>();
    /** The document version each document's list was checked at. */
    private readonly checkedVersions = new Map<UriKey, number>();

    has(uri: UriKey): boolean {
        return this.byUri.has(uri);
    }

    get(uri: UriKey): ExtendedDiagnostic[] | undefined {
        return this.byUri.get(uri);
    }

    [Symbol.iterator](): IterableIterator<[UriKey, ExtendedDiagnostic[]]> {
        return this.byUri.entries();
    }

    /**
     * Replace one document's diagnostics, without telling anyone.
     *
     * Callers that change several documents write each and {@link notify}
     * once. `documentUri` is passed rather than parsed from `uri`, because
     * each caller already holds the one it has always drawn with.
     *
     * With `moved` the list describes the document at that version. Without it
     * the list describes whatever the last check did.
     *
     * An id of the list before still names its finding if that is kept: a
     * second key pressed in SpeedFix is sent before the first action has
     * changed the list.
     */
    write(uri: UriKey, documentUri: vscode.Uri, diagnostics: ExtendedDiagnostic[], moved?: MovedList): void {
        const from = moved?.from ?? diagnostics;
        this.follow(uri, new Map(diagnostics.map((d, i) => [from[i], d])));
        this.byUri.set(uri, diagnostics);
        this.generations.set(uri, ++this.lastGeneration);
        if (moved) this.checkedVersions.set(uri, moved.version);
        this.collection.set(documentUri, diagnostics);
    }

    /**
     * {@link write} for a finished check of the text at `version`, which has
     * always drawn before it records. A write leaves the version as it was:
     * what it removes does not change what the rest describe.
     *
     * A check that finds the same again keeps the generation, and with it the
     * ids. Every ignore and fix is followed by a check, and a key pressed in
     * SpeedFix as its answer lands would otherwise name a list just replaced:
     * the fix was refused, and the panel had gone on to the next finding.
     */
    publishCheck(documentUri: vscode.Uri, diagnostics: ExtendedDiagnostic[], version: number): void {
        // The store first, then the collection, as write() does: whatever the
        // collection notifies (a code-action request, the web's card) reads
        // the store and must find the findings it is being told about.
        const uri = uriKey(documentUri);
        const same = this.checkedVersions.get(uri) === version && sameFindings(this.byUri.get(uri), diagnostics);
        if (same) {
            const before = this.byUri.get(uri) ?? [];
            this.follow(uri, new Map(before.map((d, i) => [d, diagnostics[i]])));
        } else {
            this.earlier.delete(uri);
            this.generations.set(uri, ++this.lastGeneration);
        }
        this.byUri.set(uri, diagnostics);
        this.checkedVersions.set(uri, version);
        this.collection.set(documentUri, diagnostics);
    }

    /** Keep the ids of `uri`'s lists so far over a list about to replace them, where `now` says what each finding becomes. */
    private follow(uri: UriKey, now: ReadonlyMap<ExtendedDiagnostic | undefined, ExtendedDiagnostic | undefined>): void {
        const lists = [...(this.earlier.get(uri) ?? []), [this.generations.get(uri) ?? 0, this.byUri.get(uri) ?? []] as const];
        this.earlier.set(uri, new Map(lists.slice(-FOLLOWED_LISTS).map(([generation, list]) => [generation, list.map((d) => d && now.get(d))])));
    }

    /** Whether `document`'s list was checked at its current text, so its ranges hold the text they were found at. */
    isCurrent(document: vscode.TextDocument): boolean {
        return this.checkedVersions.get(uriKey(document.uri)) === document.version;
    }

    /** The id the finding at `index` of `uri`'s current list goes by. */
    idOf(uri: UriKey, index: number): DiagId {
        return diagId(this.generations.get(uri) ?? 0, index);
    }

    /**
     * The finding `id` names in `document`, only if it is safe to act on:
     * the finding is in the document's current list, and that list was checked
     * at the document's current text. Otherwise `undefined`, and the caller
     * re-checks rather than edit or ignore by a range that no longer holds
     * the text it was found at (two fixes in a row on one line, or an edit
     * typed since the check).
     */
    resolve(id: string, document: vscode.TextDocument): ResolvedDiagnostic | undefined {
        const uri = uriKey(document.uri);
        const parsed = parseDiagId(id);
        const diagnostics = this.byUri.get(uri);
        if (parsed === undefined || diagnostics === undefined) return undefined;
        if (!this.isCurrent(document)) return undefined;
        const generation = this.generationOf(uri);
        const list = parsed.generation === generation ? diagnostics : this.earlier.get(uri)?.get(parsed.generation);
        const diagnostic = list?.[parsed.index];
        const index = diagnostic === undefined ? -1 : diagnostics.indexOf(diagnostic);
        return diagnostic === undefined || index === -1 ? undefined : { diagnostic, index, diagnostics, generation };
    }

    /** Which list `uri` has now, for {@link holds} after an await. */
    generationOf(uri: UriKey): number {
        return this.generations.get(uri) ?? 0;
    }

    /**
     * Whether `uri`'s list is still the one of `generation`. An action that
     * awaited (a fix, an ignore) asks before writing the list it computed
     * from: a check that landed meanwhile replaced it, and the action's list
     * would put back what that check took out.
     */
    holds(uri: UriKey, generation: number): boolean {
        return this.generations.get(uri) === generation;
    }

    /**
     * Forget one document altogether, when it is closed for good (the
     * browser extension's documents are gone once the page moves on):
     * nothing kept for it, here or drawn, and its ids resolve to nothing.
     */
    forget(uri: UriKey, documentUri: vscode.Uri): void {
        this.byUri.delete(uri);
        this.earlier.delete(uri);
        this.generations.delete(uri);
        this.checkedVersions.delete(uri);
        this.collection.delete(documentUri);
    }

    /** The documents with findings at `uri`: that file, or the files in that folder. */
    urisAt(uri: vscode.Uri): vscode.Uri[] {
        const at = uriKey(uri);
        return [...this.byUri.keys()]
            .filter(key => key === at || key.startsWith(`${at}/`))
            .map(key => vscode.Uri.parse(key));
    }

    /** Drop everything, silently: used before a full re-check that will publish afresh. */
    clear(): void {
        this.collection.clear();
        this.byUri.clear();
        this.earlier.clear();
        this.generations.clear();
        this.checkedVersions.clear();
    }

    /**
     * Run `listener` on every {@link notify}, after the ones registered before it.
     *
     * A plain list rather than a `vscode.EventEmitter`: an emitter catches what
     * a listener throws, and an exception here has always propagated to the
     * caller, which is what a check relies on to abandon a half-applied result.
     */
    onChange(listener: () => void): void {
        this.listeners.push(listener);
    }

    notify(): void {
        for (const listener of this.listeners) listener();
    }

    dispose(): void {
        this.collection.dispose();
    }
}

/**
 * What the user just silenced, applied to checks that were already running.
 *
 * Adding a word or deactivating a rule reaches the core at once, but a check
 * started a moment earlier still answers with the old findings. These sets
 * filter those answers until the re-check that follows has landed.
 */
export class Suppression {
    readonly words = new Set<string>();
    readonly rules = new Set<string>();
}
