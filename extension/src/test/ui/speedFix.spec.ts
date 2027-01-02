/**
 * SpeedFix, driven through its own UI: the keys a user presses, and what the
 * editor and the workspace look like afterwards. The scenarios are shared with
 * the browser extension's panel (speedFixScenarios.ts); what is here besides
 * them is about VS Code's window.
 */
import { expect, test, type FrameLocator } from '@playwright/test';
import * as fs from 'node:fs';
import * as path from 'node:path';

import { SPEEDFIX_SCENARIOS, type SpeedFixDriver } from './speedFixScenarios';
import { editorText, launchVSCode, openSpeedFix, runCommand, waitForSquiggles, type VSCodeWindow } from './vscodeWindow';

let window: VSCodeWindow;

test.afterEach(async () => {
    await window?.app.close();
});

const driver: SpeedFixDriver = {
    async open(file) {
        window = await launchVSCode('uiSpeedFix', file);
        await waitForSquiggles(window.page);
        return openSpeedFix(window.page);
    },
    press: (key) => window.page.keyboard.press(key),
    editorText: () => editorText(window.page),
    dictionary: async () => {
        const file = path.join(window.workspace, '.languagecheck', 'dictionary.txt');
        return fs.existsSync(file) ? fs.readFileSync(file, 'utf8') : '';
    },
    panelTab: () => window.page.locator('.tab', { hasText: 'SpeedFix' }),
};

for (const scenario of SPEEDFIX_SCENARIOS) {
    test(scenario.name, () => scenario.run(driver, expect));
}

/** Every pair of the header's visible parts that lie over each other, any part outside it, and a progress bar too short to see. */
async function headerOverlaps(panel: FrameLocator): Promise<string[]> {
    return panel.locator('.header').evaluate((header) => {
        const parts = [...header.querySelectorAll('.scope-btn, .progress-text, .progress-bar, .shortcut, .help-btn')]
            .map((element) => ({ name: element.textContent?.trim() || element.className, box: element.getBoundingClientRect() }))
            .filter(({ box }) => box.width > 0);
        const outer = header.getBoundingClientRect();
        const found = parts.filter(({ box }) => box.left < outer.left || box.right > outer.right).map(({ name }) => `${name} sticks out`);
        const bar = header.querySelector('.progress-bar');
        if (bar !== null && bar.getBoundingClientRect().width < 20) found.push('the progress bar is squeezed');
        for (const [i, a] of parts.entries()) {
            for (const b of parts.slice(i + 1)) {
                const across = Math.min(a.box.right, b.box.right) - Math.max(a.box.left, b.box.left);
                const down = Math.min(a.box.bottom, b.box.bottom) - Math.max(a.box.top, b.box.top);
                // Under half a pixel is rounding: the scope buttons share an edge.
                if (across > 0.5 && down > 0.5) found.push(`${a.name} over ${b.name}`);
            }
        }
        return found;
    });
}

async function resize(width: number): Promise<void> {
    await window.app.evaluate(({ BrowserWindow }, w) => BrowserWindow.getAllWindows()[0]!.setSize(w, 700), width);
}

test('a narrow panel keeps the ? button and hides the rest of the legend', async () => {
    window = await launchVSCode('uiSpeedFix', 'apply.md');
    await waitForSquiggles(window.page);
    // Only the two editors share the window, so its width sets the panel's.
    // Before the panel opens: with it focused, the palette's keys reach it.
    await runCommand(window.page, 'View: Toggle Secondary Side Bar Visibility');
    await runCommand(window.page, 'View: Close Primary Side Bar');
    await resize(1600);
    const panel = await openSpeedFix(window.page);
    const legend = panel.locator('.shortcut');
    await expect(legend.first()).toBeVisible();
    await resize(600);
    await expect(legend.first()).toBeHidden();
    await panel.locator('.help-btn').click();
    await expect(panel.locator('dialog.help')).toBeVisible();
});

test('nothing in the header overlaps, down to the narrowest panel', async () => {
    window = await launchVSCode('uiSpeedFix', 'grammar.md');
    // This file alone, so that workspace scope has none left after it.
    fs.appendFileSync(path.join(window.workspace, '.languagecheck.yaml'), 'include: [grammar.md]\n');
    await waitForSquiggles(window.page);
    const panel = await openSpeedFix(window.page);
    const header = panel.locator('.header');
    const progress = panel.locator('.progress-text');
    // The header's own width is set, not the window's: 220 px is the narrowest
    // VS Code makes an editor column, and every width above it is reachable.
    const sweep = async (state: string): Promise<void> => {
        const found: Record<string, string[]> = {};
        for (let width = 220; width <= 800; width += 10) {
            await header.evaluate((element, w) => { element.setAttribute('style', `width: ${w}px`); }, width);
            const overlaps = await headerOverlaps(panel);
            if (overlaps.length > 0) found[width] = overlaps;
        }
        expect(found, state).toEqual({});
    };
    await expect(progress).toHaveText('1 / 2');
    await sweep('file scope, with findings');
    await window.page.keyboard.press('w');
    await expect(progress).toContainText('(1 file)');
    await sweep('workspace scope, with findings');
    // A big project's counts, put in the text itself; the next finding renews it.
    await progress.evaluate((element) => { element.firstChild!.nodeValue = '1234 / 5678 '; });
    await expect(progress).toContainText('1234 / 5678 (1 file)');
    await sweep('workspace scope, with four-digit counts');
    await window.page.keyboard.press('i');
    await expect(progress).toContainText('1 / 1');
    // Refused while the first one's re-check is still renewing the findings,
    // so pressed until it lands; with none left it does nothing.
    await expect(async () => {
        await window.page.keyboard.press('i');
        await expect(panel.locator('.all-done-text')).toBeVisible({ timeout: 1_000 });
    }).toPass({ timeout: 15_000 });
    await sweep('workspace scope, none left');
    await window.page.keyboard.press('w');
    await sweep('file scope, none left');
});

test('the buttons at the bottom are whole, down to the narrowest panel', async () => {
    // Two findings, so that Next is there to press.
    window = await launchVSCode('uiSpeedFix', 'grammar.md');
    await waitForSquiggles(window.page);
    const panel = await openSpeedFix(window.page);
    await expect(panel.locator('.nav-btn')).toHaveText(['SSkip', 'Previous', 'Next', 'RRefresh']);
    // The arrows are drawn, not typed, and in the middle of their keys.
    const offCentre = await panel.locator('.nav-btn kbd:has(svg)').evaluateAll(keys => keys.map(key => {
        const [box, arrow] = [key, key.querySelector('path')!].map(part => part.getBoundingClientRect());
        return Math.max(
            Math.abs(box!.top + box!.bottom - arrow!.top - arrow!.bottom),
            Math.abs(box!.left + box!.right - arrow!.left - arrow!.right),
        ) / 2;
    }));
    expect(offCentre).toHaveLength(2);
    expect(Math.max(...offCentre)).toBeLessThan(0.5);
    const found: Record<string, string[]> = {};
    for (let width = 220; width <= 800; width += 10) {
        const problems = await panel.locator('.panel-root').evaluate((root, w) => {
            root.setAttribute('style', `width: ${w}px`);
            const main = root.querySelector('.main')!;
            const outer = main.getBoundingClientRect();
            const wrong = main.scrollWidth > main.clientWidth ? ['the content scrolls sideways'] : [];
            // Under 16rem within the padding there is no room for them; the `?` list has them.
            const keys = [...main.querySelectorAll(':scope .nav-btn kbd')].filter(key => key.getClientRects().length > 0).length;
            if (keys !== (w - 40 <= 256 ? 0 : 4)) wrong.push(`${keys} keys are shown`);
            for (const button of main.querySelectorAll('.nav-btn')) {
                const box = button.getBoundingClientRect();
                const name = button.textContent;
                if (box.left < outer.left || box.right > outer.right) wrong.push(`${name} sticks out`);
                if (button.scrollWidth > button.clientWidth) wrong.push(`${name} is cut off`);
                // One line of text and the padding take about 34 px.
                if (box.height > 44) wrong.push(`${name} wraps`);
            }
            return wrong;
        }, width);
        if (problems.length > 0) found[width] = problems;
    }
    expect(found).toEqual({});
});
