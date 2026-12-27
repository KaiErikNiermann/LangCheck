/**
 * What must hold in the editor whatever the user does, and what the run may
 * do to try to break it. Bombadil checks every exported property in every
 * state it captures, between random actions from the one exported generator.
 *
 * Most rules judge a rest: the run stops acting now and then and gives the
 * checker time to catch up, since marks may trail the text while it changes.
 */
import { always } from '@antithesishq/bombadil';
import { actions, extract, getFingerprint, registerCustomAction, weighted, type State } from '@antithesishq/bombadil/browser';
import { COMMAND_KEYS, commandOf, type CommandName } from './keys.ts';
import { readEditor, type EditorView, type Mark } from './readEditor.ts';
import { KNOWN, TYPOS, type Trigger } from './words.ts';

/** How long after the last action the marks may take to agree with the text. */
const SETTLE_MS = 10_000;
/** How long they then have to stay that way before the run goes on. */
const STEADY_MS = 1000;
/** How long a key's edit may take to show. An edit seen sooner than this after another key could be either's. */
const ON_ITS_WAY_MS = 400;
/**
 * How long after an edit VS Code may show hints from before it. It asks for new
 * ones 800 ms after the last change (more where the provider is slow), and does
 * not hear that they changed while it is waiting for an answer (1.151.1,
 * `InlayHintsController`). The marks are not held back so.
 */
const HINTS_REDRAWN_MS = 1500;
const LONGEST_LINE = 70;
const MOST_LINES = 14;

type Text = { file: string; lines: string[] };

/** Kept on the page between states: the extractor compares each with the last. */
type Memory = {
    last: EditorView | null;
    /** The last command that was run, until something else edits the text. */
    editedBy: CommandName | 'typing' | null;
    editedAt: number;
    /** Whether nothing else was still on its way when that command was run. */
    alone: boolean;
    /** Both files' texts as last saved by the run, with nothing edited since. */
    savedText: Record<string, string>;
    /** Whether the save key was pressed and nothing edited since. Undo back to the saved text also clears a tab's dot, but checks nothing. */
    saving: boolean;
    rest: { since: number; text: Text; agreedSince: number | null; broke: string | null; moved: string | null } | null;
    lastFix: { before: Text; after: Text } | null;
    badFix: string | null;
    badUndo: string | null;
    history: string[];
    lastDone: string;
    counts: Record<string, number>;
};
type Page = Window & { lcRun?: Memory };

const same = (a: Text, b: Text) => a.file === b.file && a.lines.join('\n') === b.lines.join('\n');
const textOf = ({ file, lines }: EditorView): Text => ({ file, lines });

function memoryOf(window: Window): Memory {
    return (window as Page).lcRun ??= {
        last: null, editedBy: null, editedAt: 0, alone: false, savedText: {}, saving: false, rest: null, lastFix: null, badFix: null, badUndo: null, history: [], lastDone: '', counts: {},
    };
}

function count(memory: Memory, what: string): void {
    memory.counts[what] = (memory.counts[what] ?? 0) + 1;
}

/**
 * Whether one of `marks` covers the text from `start` to `end`. Covers, not
 * equals: VS Code draws marks of one severity that touch or overlap as one.
 */
const covered = (marks: readonly Mark[], line: number, start: number, end: number) =>
    marks.some(m => m.line === line && m.column <= start && m.column + m.text.length >= end);

/** How the marks differ from the ones the text calls for, or null. */
function disagreement({ lines, marks }: EditorView): string | null {
    const warnings = marks.filter(m => m.severity === 'warning');
    for (const [line, text] of lines.entries()) {
        for (const { 0: word, index } of text.matchAll(/[\p{L}\p{N}_'’]+/gu)) {
            const end = index + word.length;
            const marked = covered(warnings, line, index, end);
            // A mark on several words, or from one line into the next ("re" and
            // "past" as one word split in two), says nothing about this word.
            const alone = index > 0 && end < text.trimEnd().length
                && warnings.some(m => m.line === line && m.column === index && m.text === word);
            const at = `${String(line + 1)}:${String(index + 1)}`;
            if ((TYPOS as readonly string[]).includes(word) && !marked) return `"${word}" is not marked at ${at}`;
            if ((KNOWN as readonly string[]).includes(word) && alone) return `"${word}" is marked at ${at}`;
        }
    }
    for (const mark of warnings) {
        const line = lines[mark.line] ?? '';
        const end = mark.column + mark.text.length;
        const insideWord = (at: number) => /^[\p{L}\p{N}]{2}$/u.test(line.slice(Math.max(at - 1, 0), at + 1));
        // One without text is on a line break.
        const cuts = mark.text !== '' && (insideWord(mark.column) || insideWord(end));
        if (cuts) return `a mark covers "${mark.text}", part of a word, in "${line}"`;
    }
    return null;
}

/** A hint that does not follow marked text, or null. One at the start of a line belongs to a mark on the line break before it. */
function strayHint({ hints, marks }: EditorView): string | null {
    const stray = hints.find(hint => hint.before !== '' && !covered(marks, hint.line, hint.before.length - 1, hint.before.length));
    return stray ? `a hint follows "${stray.before}"` : null;
}

/** Whether `after` is `before` with the text of one of `marks` replaced and everything else as it was. */
function replacesOneOf(marks: readonly Mark[], before: Text, after: Text): boolean {
    const [old, now] = [before.lines.join('\n'), after.lines.join('\n')];
    return marks.some(({ line, column, text }) => {
        const start = before.lines.slice(0, line).reduce((sum, l) => sum + l.length + 1, column);
        const [ahead, behind] = [old.slice(0, start), old.slice(start + text.length)];
        return now.length >= ahead.length + behind.length && now.startsWith(ahead) && now.endsWith(behind);
    });
}

/** The last steps, with the text after each edit: what a report needs to be read back. */
function note(memory: Memory, what: string): void {
    memory.history = [...memory.history.slice(-23), `${String(Math.round(performance.now()))} ${what}`];
}

function editing(memory: Memory, by: CommandName | 'typing'): void {
    memory.alone = performance.now() - memory.editedAt > ON_ITS_WAY_MS;
    memory.editedBy = by;
    memory.editedAt = performance.now();
}

function noteAction(memory: Memory, state: State): void {
    const action = state.lastAction;
    if (action === null || action === 'Wait' || typeof action === 'string') return;
    let name = Object.keys(action)[0] ?? '';
    if ('PressKey' in action) {
        const command = commandOf(action.PressKey.code);
        name = command ?? `key ${String(action.PressKey.code)}`;
        if (command === undefined) {
            if ([KEY.backspace, KEY.delete, KEY.enter].includes(action.PressKey.code)) editing(memory, 'typing');
        } else {
            count(memory, command);
            if (command === 'save') {
                delete memory.savedText[memory.last?.file ?? ''];
                memory.saving = true;
            }
            if (command === 'undo' || command === 'redo') {
                // An edit made and taken back between two captured states leaves the
                // text as it was saved, and the marks VS Code moved with it: "te" of
                // "teh". Only the next save has them put right.
                delete memory.savedText[memory.last?.file ?? ''];
                memory.saving = false;
            }
            if (command !== 'save' && command !== 'toggleHints' && command !== 'restartCore') editing(memory, command);
        }
    } else if ('TypeText' in action) {
        editing(memory, 'typing');
        name = `typed "${action.TypeText.text}"`;
    }
    note(memory, name);
    memory.lastDone = name;
}

function noteEdit(memory: Memory, before: Text, after: Text): void {
    memory.editedAt = performance.now();
    note(memory, `text: ${after.lines.join('|')}`);
    if (before.file !== after.file) {
        memory.lastFix = null;
        return;
    }
    delete memory.savedText[after.file];
    memory.saving = false;
    if (memory.editedBy === 'fix' && memory.alone) {
        if (!replacesOneOf(memory.last?.marks ?? [], before, after)) {
            memory.badFix = `a fix turned "${before.lines.join('|')}" into "${after.lines.join('|')}", which is not one mark replaced`;
        }
        memory.lastFix = { before, after };
        count(memory, 'fixes applied');
    } else if (memory.editedBy === 'undo' && memory.alone && memory.lastFix !== null && same(memory.lastFix.after, before)) {
        if (!same(memory.lastFix.before, after)) memory.badUndo = `undo gave "${after.lines.join('|')}", not "${memory.lastFix.before.lines.join('|')}"`;
        memory.lastFix = null;
        count(memory, 'fixes undone');
    } else {
        memory.lastFix = null;
    }
}

function noteRest(memory: Memory, now: EditorView, judged: boolean, wrong: string | null): void {
    const { rest } = memory;
    if (rest === null) return;
    const elapsed = performance.now() - rest.since;
    if (!same(rest.text, textOf(now))) {
        // An edit already on its way when the rest began may still land.
        if (elapsed > STEADY_MS) rest.moved = `after ${String(Math.round(elapsed))} ms the text went from "${rest.text.lines.join('|')}" to "${now.lines.join('|')}"`;
        rest.text = textOf(now);
    }
    if (wrong === null) {
        rest.agreedSince ??= performance.now();
    } else {
        if (rest.agreedSince !== null && performance.now() - rest.agreedSince > STEADY_MS / 2) rest.broke = wrong;
        rest.agreedSince = null;
    }
    const steady = !now.checking && rest.agreedSince !== null && performance.now() - rest.agreedSince > STEADY_MS && elapsed > 2 * STEADY_MS;
    if (steady || elapsed > SETTLE_MS + STEADY_MS) {
        count(memory, 'rests');
        if (judged && now.lines.some(line => TYPOS.some(typo => line.includes(typo)))) count(memory, 'rests over a typo');
        if (judged && now.hints.length > 0) count(memory, 'rests with hints');
        memory.counts['slowest to settle, ms'] = Math.max(memory.counts['slowest to settle, ms'] ?? 0, Math.round((rest.agreedSince ?? performance.now()) - rest.since));
        memory.rest = null;
        memory.lastDone = 'rested';
    }
}

const view = extract(state => {
    const memory = memoryOf(state.window);
    const now = readEditor(state.document);
    const trigger = (state.document.documentElement.dataset['lcTrigger'] ?? 'onChange') as Trigger;
    noteAction(memory, state);
    if (memory.last !== null && !same(textOf(memory.last), textOf(now))) noteEdit(memory, textOf(memory.last), textOf(now));

    // With the default trigger a file is only checked when saved, so its
    // marks answer for the text as it was then.
    const text = now.lines.join('\n');
    if (memory.saving && memory.last?.unsaved === true && !now.unsaved && memory.last.file === now.file) memory.savedText[now.file] = text;
    const checked = trigger === 'onChange' || (!now.unsaved && memory.savedText[now.file] === text);
    // Four spaces at the start of a line make it code, which is not checked.
    const prose = !now.lines.some(line => /^\s{4}/u.test(line));
    const judged = checked && prose;
    const hintsRedrawn = performance.now() - memory.editedAt > HINTS_REDRAWN_MS;
    const wrong = judged ? disagreement(now) ?? (hintsRedrawn ? strayHint(now) : null) : null;

    const elapsed = memory.rest === null ? 0 : performance.now() - memory.rest.since;
    noteRest(memory, now, judged, wrong);
    memory.last = now;
    const late = elapsed > SETTLE_MS;
    return {
        ...now,
        trigger,
        resting: memory.rest !== null,
        settledEdits: performance.now() - memory.editedAt > ON_ITS_WAY_MS,
        lateMarks: late ? wrong : null,
        lateChecking: late && now.checking,
        broke: memory.rest?.broke ?? null,
        moved: memory.rest?.moved ?? null,
        badFix: memory.badFix,
        badUndo: memory.badUndo,
        // Every other fix is taken back before anything else happens.
        takingBack: memory.lastFix !== null && (memory.counts['fixes applied'] ?? 0) % 2 === 1,
        history: memory.history,
        lastDone: memory.lastDone,
    };
});

const targets = extract(state => {
    const inside = ({ left, top, width, height }: DOMRect, x: number) => ({ x: left + Math.min(x, width / 2), y: top + height / 2 });
    // Only where the text is on top: a click on the file explorer beside a line
    // scrolled sideways, or on a menu over it, does something else altogether.
    const within = ({ x, y }: { x: number; y: number }) =>
        state.document.elementFromPoint(x, y)?.closest('.view-lines, .view-overlays, .cursors-layer') != null;
    const lines = [...state.document.querySelectorAll('.editor-group-container .view-line')];
    const at = (box: DOMRect, x: number) => {
        const point = inside(box, x);
        const line = lines.find(l => { const { top, bottom } = l.getBoundingClientRect(); return point.y >= top && point.y < bottom; });
        return line && within(point) ? [{ fingerprint: getFingerprint(line), point }] : [];
    };
    return {
        lines: lines.flatMap(line => at(line.firstElementChild?.getBoundingClientRect() ?? line.getBoundingClientRect(), 1000)),
        marks: [...state.document.querySelectorAll('.editor-group-container .squiggly-warning')].flatMap(mark => at(mark.getBoundingClientRect(), 1000)),
    };
});

// ---- what must hold

/** Every misspelling is marked, no known word is, and no mark cuts a word, soon after the text stops changing. */
export const marksMatchTheText = always(() => view.current.lateMarks === null);
/** Marks that came right stay right: no late answer about older text replaces them. */
export const marksStayRight = always(() => view.current.broke === null);
/** The text changes only when the user acts. */
export const textIsLeftAlone = always(() => view.current.moved === null);
/** A quick fix replaces marked text and nothing else. */
export const fixReplacesOnlyTheMark = always(() => view.current.badFix === null);
/** Undoing a fix gives back exactly the text it changed. */
export const undoTakesTheFixBack = always(() => view.current.badUndo === null);
/** The status bar does not go on saying "Checking..." once nothing changes. */
export const checkingEnds = always(() => !view.current.lateChecking);
/** Nothing the run can do is an error to the user. */
export const noErrorIsShown = always(() => view.current.errors.length === 0);

// ---- what the run may do

const KEY = { backspace: 8, enter: 13, escape: 27, end: 35, home: 36, left: 37, up: 38, right: 39, down: 40, delete: 46 };
const press = (code: number) => ({ PressKey: { code } });
const command = (name: CommandName) => press(COMMAND_KEYS[name].code);

const rest = registerCustomAction('rest', async (_document, window) => {
    const memory = memoryOf(window);
    if (memory.last !== null) {
        memory.rest = { since: performance.now(), text: textOf(memory.last), agreedSince: null, broke: null, moved: null };
    }
    await Promise.resolve();
});

const tooBig = () => view.current.lines.length > MOST_LINES || view.current.lines.some(line => line.length > LONGEST_LINE);
const typing = actions(() => [{ TypeText: { text: { Regexp: `(${[...TYPOS, ...KNOWN].join('|')})[ .]` } } }]);
const moving = actions(() => [KEY.end, KEY.home, KEY.left, KEY.up, KEY.right, KEY.down].map(code => press(code)));
const deleting = actions(() => [press(KEY.backspace), press(KEY.delete)]);

// Not while a fix is on its way: it can open a menu, and Enter picks from that.
const breaking = actions(() => (view.current.settledEdits ? [press(KEY.enter)] : []));
const escapeMenu = actions(() => (view.current.menu ? [press(KEY.escape)] : []));

const user = weighted([
    [30, typing],
    [12, moving],
    [8, deleting],
    [6, breaking],
    [6, actions(() => targets.current.lines.map(target => ({ Click: target })))],
    [10, actions(() => targets.current.marks.map(target => ({ Click: target })))],
    [10, actions(() => [command('fix')])],
    [6, actions(() => [command('undo')])],
    [3, actions(() => [command('redo')])],
    [4, actions(() => [command('otherFile')])],
    [5, actions(() => [command('save')])],
    [1, actions(() => [command('toggleHints')])],
    [1, actions(() => [command('restartCore')])],
    [1, actions(() => [press(KEY.escape)])],
    [6, actions(() => [view.current.trigger === 'onSave' && view.current.unsaved ? command('save') : rest()])],
]).when(() => !view.current.menu && !view.current.resting && !view.current.takingBack && view.current.typing && !tooBig());

/**
 * What a person does next: wait for the marks after saving, then go through
 * them, and take a fix back. Left to chance alone, hardly any fix
 * is made while nothing else is changing, which is when it can be judged.
 */
const followUp = actions(() => {
    if (view.current.menu || view.current.resting || !view.current.typing || tooBig()) return [];
    const quiet = view.current.settledEdits;
    if (view.current.takingBack) return [quiet ? command('undo') : 'Wait' as const];
    switch (view.current.lastDone) {
        case 'save': { return view.current.unsaved ? [] : [rest()]; }
        case 'rested': { return targets.current.marks.map(target => ({ Click: target })); }
        case 'Click': { return quiet ? [command('fix')] : []; }
        default: { return []; }
    }
});

/** The one export, so the weights hold: each exported generator would get an equal share. */
export const run = weighted([
    [1000, escapeMenu],
    [100, user],
    [200, followUp],
    [100, actions(() => (!view.current.menu && view.current.typing && !view.current.resting && tooBig() ? [command('startOver')] : []))],
    [50, actions(() => (view.current.typing || view.current.resting ? [] : targets.current.lines.map(target => ({ Click: target }))))],
    [1, actions(() => ['Wait' as const])],
]);
