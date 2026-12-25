import { defineConfig } from '@playwright/test';

/** `just explore-vscode`: Playwright only opens and closes the windows; Bombadil does the acting. */
export default defineConfig({
    testDir: '.',
    testMatch: 'explore.ts',
    // A window per check trigger, side by side.
    fullyParallel: true,
    workers: 2,
    retries: 0,
    reporter: [['list']],
    outputDir: '../.vscode-test/explore',
});
