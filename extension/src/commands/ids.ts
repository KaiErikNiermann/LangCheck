/**
 * Every command the extension registers, with the arguments each one takes.
 *
 * The manifest's commands come from `generated/meta.ts`; the rest are
 * registered in code but deliberately left out of package.json, because they
 * are invoked from hints, code actions and webviews with arguments, never from
 * the command palette. The wrappers below are the only way the extension names
 * a command, so an id typo or a wrong argument list fails to compile.
 */
import * as vscode from 'vscode';

import type { DiagId } from '../diagnostics/diagnostic';

import { commands as manifestCommands } from '../generated/meta';
import type { UriKey } from '../shared/documents';

export const INTERNAL_COMMANDS = {
    addToDictionary: 'language-check.addToDictionary',
    applyFix: 'language-check.applyFix',
    checkFiles: 'language-check.checkFiles',
    checkOnly: 'language-check.checkOnly',
    configStatus: 'language-check.configStatus',
    deactivateRule: 'language-check.deactivateRule',
    excludeFiles: 'language-check.excludeFiles',
    fixAllSpellingInFile: 'language-check.fixAllSpellingInFile',
    fixAllSpellingInWorkspace: 'language-check.fixAllSpellingInWorkspace',
    hideLatexEnvHint: 'language-check.hideLatexEnvHint',
    ignoreDiagnostic: 'language-check.ignoreDiagnostic',
} as const;

export const COMMANDS = { ...manifestCommands, ...INTERNAL_COMMANDS } as const;

export type CommandId = (typeof COMMANDS)[keyof typeof COMMANDS];

/** The arguments of each command that takes any. */
interface CommandArgs {
    'language-check.addToDictionary': [word: string];
    'language-check.applyFix': [diagnosticId: DiagId, suggestion: string];
    'language-check.checkFiles': [paths: readonly string[], setExcludeAside?: boolean];
    'language-check.checkOnly': [patterns: readonly string[]];
    'language-check.configStatus': [uri?: string];
    'language-check.deactivateRule': [ruleId: string];
    'language-check.excludeFiles': [patterns: readonly string[]];
    'language-check.fixAllSpellingInFile': [uri: UriKey, word: string, replacement: string];
    'language-check.fixAllSpellingInWorkspace': [word: string, replacement: string];
    'language-check.hideLatexEnvHint': [envName: string];
    'language-check.ignoreDiagnostic': [diagnosticId: DiagId];
    'language-check.ignoreSelection': [uri?: UriKey, startOffset?: number, endOffset?: number];
    'language-check.installPack': [language: string];
    'language-check.skipLatexCommand': [cmdName: string];
    'language-check.skipLatexEnv': [envName: string];
}

export type ArgsOf<C extends CommandId> = C extends keyof CommandArgs ? CommandArgs[C] : [];

/** A handler for every command, typed by its arguments. */
export type AllCommandHandlers = { [C in CommandId]: (...args: ArgsOf<C>) => unknown };

/** Some of the handlers: what one group of commands provides. */
export type CommandHandlers = Partial<AllCommandHandlers>;

export function registerCommand<C extends CommandId>(id: C, handler: (...args: ArgsOf<C>) => unknown): vscode.Disposable {
    return vscode.commands.registerCommand(id, handler as (...args: unknown[]) => unknown);
}

export function executeCommand<R = unknown, C extends CommandId = CommandId>(id: C, ...args: ArgsOf<C>): Thenable<R> {
    return vscode.commands.executeCommand<R>(id, ...args);
}

/** A command reference for a hint or a code action, which VS Code runs with these arguments. */
export function commandLink<C extends CommandId>(id: C, title: string, ...args: ArgsOf<C>): vscode.Command {
    return { command: id, title, arguments: args };
}
