/** A squiggle, by the text it is drawn under. */
export type Mark = { line: number; column: number; text: string; severity: 'warning' | 'other' };

/** What the window shows. Type aliases throughout: Bombadil takes only those as JSON. */
export type EditorView = {
    file: string;
    unsaved: boolean;
    lines: string[];
    marks: Mark[];
    /** Inline suggestions, by the document text in front of each. */
    hints: { line: number; before: string }[];
    checking: boolean;
    errors: string[];
    typing: boolean;
    /** Whether a menu of quick fixes is open, which takes the keys. */
    menu: boolean;
};

/**
 * Reads the active editor from the page. Runs inside VS Code's window, called
 * by the specification and, serialized, by the runner: it can use nothing
 * from outside its own body.
 */
export function readEditor(page: Document = document): EditorView {
    // VS Code draws hints as injected text, `dyn-rule-*` spans among the document's own.
    const INJECTED = '[class*="dyn-rule-"], [class*="ghost-text"]';
    const plain = (text: string) => text.replaceAll('\u00A0', ' ').replaceAll('\u200B', '');
    const editor = page.querySelector('.editor-group-container.active .monaco-editor') ?? page.querySelector('.editor-group-container .monaco-editor');
    const drawn = [...editor?.querySelectorAll('.view-line') ?? []]
        .map(element => ({ element, box: element.getBoundingClientRect() }))
        .toSorted((a, b) => a.box.top - b.box.top);

    const hints: EditorView['hints'] = [];
    const rows = drawn.map(({ element, box }, line) => {
        const characters: { text: string; middle: number }[] = [];
        let inHint: Element | null = null;
        const walker = page.createTreeWalker(element, NodeFilter.SHOW_TEXT);
        for (let node = walker.nextNode(); node; node = walker.nextNode()) {
            const injected = node.parentElement?.closest(INJECTED) ?? null;
            if (injected) {
                // One hint can be several spans in a row.
                if (inHint === null && (node.textContent ?? '').includes('→')) {
                    hints.push({ line, before: characters.map(c => c.text).join('') });
                }
                inHint = injected;
                continue;
            }
            inHint = null;
            const range = page.createRange();
            const content = node.textContent ?? '';
            for (let i = 0; i < content.length; i++) {
                const text = plain(content.charAt(i));
                if (text === '') continue;
                range.setStart(node, i);
                range.setEnd(node, i + 1);
                const at = range.getBoundingClientRect();
                characters.push({ text, middle: at.left + at.width / 2 });
            }
        }
        return { box, characters };
    });

    const marks: Mark[] = [];
    for (const squiggle of editor?.querySelectorAll('.squiggly-error, .squiggly-warning, .squiggly-info, .squiggly-hint') ?? []) {
        const at = squiggle.getBoundingClientRect();
        const middle = at.top + at.height / 2;
        const line = rows.findIndex(({ box }) => middle >= box.top && middle < box.bottom);
        const characters = rows[line]?.characters ?? [];
        const under = characters.map((c, column) => ({ ...c, column })).filter(c => c.middle > at.left && c.middle < at.right);
        marks.push({
            line,
            column: under[0]?.column ?? -1,
            text: under.map(c => c.text).join(''),
            severity: squiggle.classList.contains('squiggly-warning') ? 'warning' : 'other',
        });
    }

    const tab = page.querySelector('.editor-group-container .tab.active');
    return {
        file: tab?.getAttribute('data-resource-name') ?? '',
        unsaved: tab?.classList.contains('dirty') ?? false,
        lines: rows.map(({ characters }) => characters.map(c => c.text).join('')),
        marks,
        hints,
        checking: [...page.querySelectorAll('.statusbar-item')].some(item => item.textContent?.includes('Checking...')),
        errors: [...page.querySelectorAll('.notification-toast')]
            .filter(toast => toast.querySelector('.codicon-error') !== null)
            .map(toast => toast.textContent ?? ''),
        typing: page.activeElement?.closest('.monaco-editor') != null,
        menu: [...page.querySelectorAll('.action-widget')].some(widget => widget.getClientRects().length > 0 && widget.textContent !== ''),
    };
}
