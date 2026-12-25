/**
 * Everything the run can do besides typing and clicking in the text. Each
 * command sits on a function key in the throwaway profile, so the run reaches
 * these and no other command.
 */
export const COMMAND_KEYS = {
    // Applies the first suggestion. Where there is none, VS Code opens the menu
    // instead, on "Add to dictionary": the run closes it (`escapeMenu`).
    fix: { key: 'f4', code: 115, command: 'editor.action.autoFix' },
    otherFile: { key: 'f5', code: 116, command: 'workbench.action.nextEditor' },
    undo: { key: 'f6', code: 117, command: 'undo' },
    redo: { key: 'f7', code: 118, command: 'redo' },
    startOver: {
        key: 'f8', code: 119, command: 'runCommands',
        args: { commands: ['editor.action.selectAll', { command: 'type', args: { text: 'The cat sat on teh mat.\n\nThe dog can recieve the tree.\n' } }] },
    },
    save: { key: 'f9', code: 120, command: 'workbench.action.files.save' },
    toggleHints: { key: 'f11', code: 122, command: 'language-check.toggleInlayHints' },
    restartCore: { key: 'f12', code: 123, command: 'language-check.restartLanguageServer' },
} as const;

export type CommandName = keyof typeof COMMAND_KEYS;

/** The command a key code runs, if it is one of ours. */
export function commandOf(code: number): CommandName | undefined {
    return (Object.keys(COMMAND_KEYS) as CommandName[]).find(name => COMMAND_KEYS[name].code === code);
}

/** The profile's keybindings.json. */
export function keybindings(): { key: string; command: string; args?: unknown }[] {
    return Object.values(COMMAND_KEYS).map(({ code: _, ...binding }) => binding);
}
