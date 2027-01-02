/**
 * SpeedFix's behaviour, written once and run against both hosts of the panel:
 * VS Code's webview (speedFix.spec.ts) and the browser extension's panel tab
 * (web/test/e2e/realPathSpeedFix.spec.ts). Each host supplies a driver; what a
 * user sees and what the keys do must not differ between them.
 *
 * The documents are the files in fixtures/uiSpeedFix. Expectations about the
 * document name the line a key changed, not the whole text: the hosts render
 * a document differently (VS Code collapses blank lines in what it draws).
 *
 * Only `import type` here: each suite brings its own Playwright, and a second
 * copy loaded at run time is an error.
 */
import type { Expect, FrameLocator, Locator } from '@playwright/test';

/** The fixture documents, by file name in fixtures/uiSpeedFix. */
export type SpeedFixFixture = 'apply.md' | 'dictionary.md' | 'grammar.md' | 'ignore.md' | 'markup.md' | 'neighbours.md' | 'rapid.md' | 'several.md';

export interface SpeedFixDriver {
    /** Open `fixture`, wait for its findings, open SpeedFix and give it the keyboard. */
    open(fixture: SpeedFixFixture): Promise<Pick<FrameLocator, 'locator'>>;
    /** Press a key in the panel. */
    press(key: string): Promise<void>;
    /** The document's text, as the host's editor holds it. */
    editorText(): Promise<string>;
    /** What the workspace dictionary holds. */
    dictionary(): Promise<string>;
    /** The panel itself (VS Code's editor tab, the browser tab): seen while it is open. */
    panelTab(): Locator | { count(): Promise<number> };
}

export interface SpeedFixScenario {
    readonly name: string;
    run(driver: SpeedFixDriver, expect: Expect): Promise<void>;
}

/** Long enough for a refresh's check to have come back. */
const RECHECK_SETTLE_MS = 3_000;
/** How often a refused key is pressed again before the test gives up. */
const MAX_RETRIES = 5;
/** More suggestions than the panel shows, as LanguageTool often gives. */
const MANY_SUGGESTIONS = 12;

export const SPEEDFIX_SCENARIOS: readonly SpeedFixScenario[] = [
    {
        name: 'shows the finding with its suggestions first, then the dictionary and ignore actions',
        async run(driver, expect) {
            const panel = await driver.open('apply.md');
            await expect(panel.locator('.error-text')).toHaveText('Teh');
            await expect(panel.locator('.action .action-title')).toHaveText(['The', 'Th', 'Tea', 'Add to Dictionary', 'Ignore']);
            await expect(panel.locator('.progress-text')).toHaveText('1 / 1');
        },
    },
    {
        name: 'the context line is shown as text, markup characters and all, with the finding highlighted',
        async run(driver, expect) {
            const panel = await driver.open('markup.md');
            await expect(panel.locator('.error-text')).toHaveText('teh');
            await expect(panel.locator('.context')).toHaveText('A teh line where 1 < 2 & "quotes" stay.');
            await expect(panel.locator('.context .highlight')).toHaveText('teh');
            await expect(panel.locator('.context > *')).toHaveCount(1);
        },
    },
    {
        name: 'a number key applies that suggestion to the document',
        async run(driver, expect) {
            const panel = await driver.open('apply.md');
            await expect(panel.locator('.error-text')).toHaveText('Teh');
            await driver.press('1');
            await expect.poll(() => driver.editorText()).toContain('The cat sat on the mat.');
            await expect(panel.locator('.all-done-text')).toHaveText('All done! No more issues to fix.');
        },
    },
    {
        name: 'Enter applies the selected action, and the arrow keys move the selection',
        async run(driver, expect) {
            const panel = await driver.open('apply.md');
            await expect(panel.locator('.action.selected .action-title')).toHaveText('The');
            await driver.press('ArrowDown');
            await driver.press('ArrowDown');
            await expect(panel.locator('.action.selected .action-title')).toHaveText('Tea');
            await driver.press('Enter');
            await expect.poll(() => driver.editorText()).toContain('Tea cat sat on the mat.');
        },
    },
    {
        // A check that finds the same again re-sends the findings. Moving the
        // selection back to the first would make Enter apply another action
        // than the one the user had selected.
        name: 'a re-check that finds the same again keeps the selected action',
        async run(driver, expect) {
            const panel = await driver.open('apply.md');
            await expect(panel.locator('.error-text')).toHaveText('Teh');
            await driver.press('ArrowDown');
            await driver.press('ArrowDown');
            await driver.press('r');
            await new Promise((resolve) => setTimeout(resolve, RECHECK_SETTLE_MS));
            await expect(panel.locator('.action.selected .action-title')).toHaveText('Tea');
            await driver.press('Enter');
            await expect.poll(() => driver.editorText()).toContain('Tea cat sat on the mat.');
        },
    },
    {
        // The bundled engine gives three suggestions at most, so more are put
        // into the findings on their way to the panel.
        name: 'with more suggestions than are shown, the arrow keys stay on the actions that are',
        async run(driver, expect) {
            const panel = await driver.open('apply.md');
            await expect(panel.locator('.error-text')).toHaveText('Teh');
            await panel.locator('.panel-root').evaluate((root, count) => {
                const suggestions = Array.from({ length: count }, (_, i) => `fix ${i + 1}`);
                // Where the data is read, since the panel's own listener was
                // there first and so runs before any added here.
                const event = root.ownerDocument.defaultView!.MessageEvent.prototype;
                const read = Object.getOwnPropertyDescriptor(event, 'data')!.get!;
                Object.defineProperty(event, 'data', {
                    get(this: unknown): unknown {
                        const data = read.call(this) as { type?: string; payload: object[] } | null;
                        if (data?.type !== 'setDiagnostics') return data;
                        return { ...data, payload: data.payload.map((finding) => ({ ...finding, suggestions, suggestionLabels: suggestions })) };
                    },
                });
            }, MANY_SUGGESTIONS);
            await driver.press('r');
            const titles = panel.locator('.action .action-title');
            const selected = panel.locator('.action.selected');
            const walk = async (): Promise<void> => {
                await expect(selected.locator('.action-title')).toHaveText('fix 1');
                for (const title of (await titles.allTextContents()).slice(1)) {
                    await driver.press('ArrowDown');
                    await expect(selected.locator('.action-title')).toHaveText(title);
                    await expect(selected).toBeInViewport({ ratio: 0.9 });
                }
                await expect(selected.locator('.action-title')).toHaveText('Ignore');
            };
            await expect(titles).toHaveCount(12);
            await walk();
            // High-performance mode shows three.
            await panel.locator('.panel-root').evaluate((root) => {
                root.ownerDocument.defaultView!.postMessage({ type: 'setLowResource', payload: true }, '*');
            });
            await expect(titles).toHaveText(['fix 1', 'fix 2', 'fix 3', 'Add to Dictionary', 'Ignore']);
            await walk();
            await driver.press('ArrowUp');
            await driver.press('Enter');
            await expect.poll(() => driver.dictionary()).toContain('Teh');
            expect(await driver.editorText()).toContain('Teh cat');
        },
    },
    {
        name: 'i ignores the finding, and a refresh does not bring it back',
        async run(driver, expect) {
            const panel = await driver.open('ignore.md');
            await expect(panel.locator('.error-text')).toHaveText('recieve');
            await driver.press('i');
            await expect(panel.locator('.all-done-text')).toBeVisible();
            await driver.press('r');
            await new Promise((resolve) => setTimeout(resolve, RECHECK_SETTLE_MS));
            await expect(panel.locator('.all-done-text')).toBeVisible();
            expect(await driver.editorText()).toContain('recieve');
        },
    },
    {
        name: 'fixing the next finding does not bring back the one ignored before it',
        async run(driver, expect) {
            const panel = await driver.open('neighbours.md');
            await expect(panel.locator('.error-text')).toHaveText('recieve');
            await driver.press('i');
            await expect(panel.locator('.error-text')).toHaveText('teh');
            await driver.press('1');
            // The line may be wrapped.
            await expect.poll(async () => (await driver.editorText()).replaceAll(/\s+/gu, ' ')).toContain('We recieve mail and the parcels.');
            await driver.press('r');
            await new Promise((resolve) => setTimeout(resolve, RECHECK_SETTLE_MS));
            await expect(panel.locator('.all-done-text')).toBeVisible();
        },
    },
    {
        name: 'a adds the word to the workspace dictionary',
        async run(driver, expect) {
            const panel = await driver.open('dictionary.md');
            await expect(panel.locator('.error-text')).toHaveText('zorblatt');
            await driver.press('a');
            await expect(panel.locator('.all-done-text')).toBeVisible();
            await expect.poll(() => driver.dictionary()).toContain('zorblatt');
        },
    },
    {
        name: 'a finding that is not about spelling has no dictionary action, and a does nothing',
        async run(driver, expect) {
            const panel = await driver.open('grammar.md');
            const word = panel.locator('.error-text');
            const progress = panel.locator('.progress-text');
            const titles = panel.locator('.action .action-title');
            const selected = panel.locator('.action.selected .action-title');
            await expect(word).toHaveText('the the');
            await expect(progress).toHaveText('1 / 2');
            await expect(titles).toHaveText(['the', 'Ignore']);
            await driver.press('a');
            // Ignore follows the suggestion directly, and is the last action.
            await driver.press('ArrowDown');
            await expect(selected).toHaveText('Ignore');
            await driver.press('ArrowDown');
            await expect(selected).toHaveText('Ignore');
            await expect(progress).toHaveText('1 / 2');
            // The spelling finding beside it has all three.
            await driver.press('l');
            await expect(word).toHaveText('zorblatt');
            await expect(titles.filter({ hasText: 'Add to Dictionary' })).toHaveCount(1);
            await driver.press('h');
            await expect(word).toHaveText('the the');
            await driver.press('ArrowDown');
            await driver.press('Enter');
            await expect(word).toHaveText('zorblatt');
            await expect(progress).toHaveText('1 / 1');
            // Whitespace collapsed: VS Code's narrow editor wraps the line.
            expect((await driver.editorText()).replaceAll(/\s+/gu, ' ')).toContain('the the');
            expect(await driver.dictionary()).toBe('');
        },
    },
    {
        name: 's skips to the next finding, and h and l move back and forth',
        async run(driver, expect) {
            const panel = await driver.open('several.md');
            const progress = panel.locator('.progress-text');
            const word = panel.locator('.error-text');
            await expect(progress).toHaveText('1 / 3');
            const first = await word.textContent();
            await driver.press('s');
            await expect(progress).toHaveText('2 / 3');
            const second = await word.textContent();
            expect(second).not.toBe(first);
            await driver.press('h');
            await expect(progress).toHaveText('1 / 3');
            await expect(word).toHaveText(first ?? '');
            await driver.press('l');
            await expect(word).toHaveText(second ?? '');
        },
    },
    {
        name: 'an action leads to the next finding, and passes none over',
        async run(driver, expect) {
            const panel = await driver.open('several.md');
            const progress = panel.locator('.progress-text');
            const word = panel.locator('.error-text');
            await expect(word).toHaveText('recieve');
            await expect(progress).toHaveText('1 / 3');
            await driver.press('i');
            await expect(progress).toHaveText('1 / 2');
            await expect(word).toHaveText('teh');
            // The ignored finding is far from the others in this file: an ignore
            // is for the words around it, and a fix among those ends it.
            // Nor is the one before it taken up again.
            await driver.press('l');
            await expect(word).toHaveText('seperately');
            await driver.press('h');
            await driver.press('1');
            await expect(progress).toHaveText('1 / 1');
            await expect(word).toHaveText('seperately');
        },
    },
    {
        // The first fix changes the line's length, so the second finding's
        // range moves; the second key comes before any re-check could.
        name: 'two fixes in quick succession on one line both land where they belong',
        async run(driver, expect) {
            const panel = await driver.open('rapid.md');
            await expect(panel.locator('.error-text')).toHaveText('alot');
            await expect(panel.locator('.action .action-title').first()).toHaveText('a lot');
            // Back to back: the second key may come before the findings are
            // re-checked, when the second finding's range is out of date. It
            // is then refused (and the panel refreshed), or it lands after
            // the re-check; it never edits by the old range.
            await driver.press('1');
            await driver.press('1');
            // Whitespace collapsed: VS Code's narrow editor wraps the line.
            const text = async (): Promise<string> => (await driver.editorText()).replaceAll(/\s+/gu, ' ');
            await expect.poll(text).toMatch(/We go a lot and rec(?:ie|ei)ve it\./u);
            // A refused key changes nothing; pressed again once the panel
            // shows the finding afresh, it lands. Bounded, so a key that is
            // never honoured fails the test.
            for (let attempt = 0; attempt < MAX_RETRIES && (await text()).includes('recieve'); attempt++) {
                await expect(panel.locator('.error-text')).toHaveText('recieve');
                await driver.press('1');
                await expect.poll(text, { timeout: RECHECK_SETTLE_MS }).toMatch(/We go a lot and rec(?:ie|ei)ve it\./u);
                await new Promise((resolve) => setTimeout(resolve, 300));
            }
            await expect.poll(text).toContain('We go a lot and receive it.');
            await expect(panel.locator('.all-done-text')).toBeVisible();
        },
    },
    {
        name: 'Escape closes the panel',
        async run(driver, expect) {
            const panel = await driver.open('apply.md');
            await expect(panel.locator('.error-text')).toHaveText('Teh');
            // Seen first, so the count of zero below cannot come from a
            // selector that matches nothing.
            await expect.poll(() => driver.panelTab().count()).toBe(1);
            await driver.press('Escape');
            await expect.poll(() => driver.panelTab().count()).toBe(0);
        },
    },
    {
        name: '? lists every key, and Escape then closes the list rather than the panel',
        async run(driver, expect) {
            const panel = await driver.open('apply.md');
            const help = panel.locator('dialog.help');
            await expect(help).toBeHidden();
            await driver.press('?');
            await expect(help).toBeVisible();
            await expect(help.locator('dd')).toContainText(['Add to dictionary', 'Close the panel']);
            // A key the panel acts on does nothing behind the list.
            await driver.press('1');
            await driver.press('Escape');
            await expect(help).toBeHidden();
            await expect.poll(() => driver.panelTab().count()).toBe(1);
            await expect(panel.locator('.error-text')).toHaveText('Teh');
        },
    },
];
