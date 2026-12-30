import { __workspace, Uri, window, workspace } from './__mocks__/vscode';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { COMMANDS } from '../commands/ids';
import { settingsCommands } from '../commands/settings';
import type { App } from '../services';

/** What the file system says of `.languagecheck.yaml`: its text, or the code of the error reading it gives. */
let config: { text: string } | { code: string };
const written: string[] = [];

const failure = (code: string) => Object.assign(new Error(`${code}: .languagecheck.yaml`), { code });

const commands = settingsCommands({
    statusBars: { setLanguage: vi.fn() },
    configState: { apply: vi.fn() },
    inlayHintEmitter: { fire: vi.fn() },
    inlayHintSwitch: { enabled: true },
    reloader: { reinitializeWithProgress: vi.fn(), reinitializeAndRecheck: vi.fn() },
} as unknown as App);

/** The commands that edit the config without asking anything first. */
const EDITS: [string, () => unknown][] = [
    ['excludeFiles', () => commands[COMMANDS.excludeFiles](['drafts/**'])],
    ['checkOnly', () => commands[COMMANDS.checkOnly](['docs/**'])],
    ['skipLatexEnv', () => commands[COMMANDS.skipLatexEnv]('listing')],
    ['selectLanguage', () => commands[COMMANDS.selectLanguage]()],
    ['manageEngines', () => commands[COMMANDS.manageEngines]()],
];

describe('a command that edits the config', () => {
    const shown = vi.spyOn(window, 'showErrorMessage');

    beforeEach(() => {
        written.length = 0;
        shown.mockClear();
        __workspace.folders = [{ uri: Uri.file('/work'), name: 'work', index: 0 }] as never;
        const read = () => ('text' in config ? Promise.resolve(new TextEncoder().encode(config.text)) : Promise.reject(failure(config.code)));
        vi.spyOn(workspace.fs, 'readFile').mockImplementation(read as never);
        vi.spyOn(workspace.fs, 'stat').mockImplementation((async (uri: Uri) => {
            const there = uri.path.endsWith('.yaml') && !('code' in config && config.code === 'FileNotFound');
            if (!there) throw failure('FileNotFound');
            return {};
        }) as never);
        vi.spyOn(workspace.fs, 'writeFile').mockImplementation((async (_uri: Uri, text: Uint8Array) => {
            written.push(new TextDecoder().decode(text));
        }) as never);
        // The first entry of a list, or of the engines all of them.
        Object.assign(window, {
            showQuickPick: (items: unknown[], options: { canPickMany?: boolean }) =>
                Promise.resolve(options.canPickMany === true ? items : items[0]),
        });
    });

    it.each(EDITS)('%s keeps what the config has', async (_name, edit) => {
        config = { text: 'rules:\n  spelling.typo:\n    severity: warning\n' };
        await edit();
        expect(written).toHaveLength(1);
        expect(written[0]).toContain('spelling.typo');
        expect(shown).not.toHaveBeenCalled();
    });

    it.each(EDITS)('%s starts one where there is none', async (_name, edit) => {
        config = { code: 'FileNotFound' };
        await edit();
        expect(written).toHaveLength(1);
        expect(shown).not.toHaveBeenCalled();
    });

    // An empty text used to stand in for the config, and the edit of it replaced the file.
    it.each(EDITS)('%s leaves a config it cannot read alone, and says so', async (_name, edit) => {
        config = { code: 'NoPermissions' };
        const result = await edit();
        expect(written).toEqual([]);
        expect(shown).toHaveBeenCalledWith('Failed to update config: NoPermissions: .languagecheck.yaml');
        expect(result ?? false).toBe(false);
    });
});
