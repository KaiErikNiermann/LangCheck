/** Commands that change settings or the config file. */
import * as path from 'path';
import * as vscode from 'vscode';

import {
    addExclude,
    addLatexListEntry,
    engineEnabled,
    setEngineEnabled,
    setInclude,
    setSpellLanguage,
    spellLanguageOf,
    type LatexList,
} from '../config/edits';
import {
    configInEffect,
    NEW_CONFIG_TEXT,
    readConfigToEdit,
    resolveConfigForEdit,
    showConfigUpdateError,
    workspaceFolderOrWarn,
    writeConfigText,
} from '../config/file';
import { globEscape } from '../config/filePatterns';
import { parseFileScope } from '../config/parsing';
import { getSetting, updateSetting } from '../config/settings';
import type { App } from '../services';
import { COMMANDS, type CommandHandlers } from './ids';

export function settingsCommands(app: App) {
    const { statusBars, configState, inlayHintEmitter, inlayHintSwitch, reloader } = app;

    /**
     * Write the config, and record what it now says.
     *
     * Recorded here and not left to the config watcher, which can miss a write
     * made just after startup: undoing the edit would then look like no change.
     * Whoever writes also reloads, for the same reason. Only the config in
     * effect is recorded: another workspace folder's is its own.
     */
    const writeAndRecord = async (uri: vscode.Uri, content: string) => {
        await writeConfigText(uri, content);
        if ((await configInEffect())?.toString() !== uri.toString()) return;
        configState.seen = { state: 'present', text: content };
        configState.apply(content);
        statusBars.setLanguage(spellLanguageOf(content));
    };

    /** Write the config and reload under it, behind a notification titled `title`. */
    const writeAndReload = async (uri: vscode.Uri, content: string, title: string) => {
        await writeAndRecord(uri, content);
        await reloader.reinitializeWithProgress(title);
    };

    /** Run `edit` on the config of `folder`. Says whether it went through, and tells the user why when not. */
    const editConfigOf = async (
        folder: vscode.WorkspaceFolder,
        edit: (targetUri: vscode.Uri) => Promise<void>,
    ): Promise<boolean> => {
        try {
            await edit(await resolveConfigForEdit(folder));
            return true;
        } catch (err) {
            showConfigUpdateError(err);
            return false;
        }
    };

    /**
     * Add a name to one of the `languages.latex` lists, then refresh the hints.
     *
     * Behind the three LaTeX inlay-hint actions. The hint goes at once, before
     * the re-check has answered.
     */
    const appendToLatexList = async (list: LatexList, name: string, message: string) => {
        const workspaceFolder = workspaceFolderOrWarn();
        if (!workspaceFolder) return;

        await editConfigOf(workspaceFolder, async (targetUri) => {
            await writeAndRecord(targetUri, addLatexListEntry(await readConfigToEdit(targetUri), list, name));
            vscode.window.showInformationMessage(message);
            inlayHintEmitter.fire();
            await reloader.reinitializeAndRecheck();
        });
    };

    return {
        [COMMANDS.toggleInlayHints]: () => {
            inlayHintSwitch.enabled = !inlayHintSwitch.enabled;
            inlayHintEmitter.fire();
            vscode.window.showInformationMessage(inlayHintSwitch.enabled
                ? vscode.l10n.t('Language Check inlay hints enabled')
                : vscode.l10n.t('Language Check inlay hints disabled'));
        },
        [COMMANDS.toggleCheckTrigger]: async () => {
            const current = getSetting('check.trigger');
            const next = current === 'onChange' ? 'onSave' : 'onChange';
            await updateSetting('check.trigger', next, vscode.ConfigurationTarget.Workspace);
            const label = next === 'onSave'
                ? vscode.l10n.t('Switched to check on save')
                : vscode.l10n.t('Switched to check on change');
            vscode.window.showInformationMessage(label);
        },
        [COMMANDS.selectLanguage]: async () => {
            const languages = [
                { label: 'en-US', description: vscode.l10n.t('English (US)') },
                { label: 'en-GB', description: vscode.l10n.t('English (UK)') },
                { label: 'de-DE', description: vscode.l10n.t('German (Germany)') },
                { label: 'de-AT', description: vscode.l10n.t('German (Austria)') },
                { label: 'fr', description: vscode.l10n.t('French') },
                { label: 'es', description: vscode.l10n.t('Spanish') },
                { label: 'pt-BR', description: vscode.l10n.t('Portuguese (Brazil)') },
                { label: 'pt-PT', description: vscode.l10n.t('Portuguese (Portugal)') },
                { label: 'it', description: vscode.l10n.t('Italian') },
                { label: 'nl', description: vscode.l10n.t('Dutch') },
                { label: 'pl', description: vscode.l10n.t('Polish') },
                { label: 'ru', description: vscode.l10n.t('Russian') },
                { label: 'uk', description: vscode.l10n.t('Ukrainian') },
                { label: 'ja', description: vscode.l10n.t('Japanese') },
                { label: 'zh', description: vscode.l10n.t('Chinese') },
                { label: 'ko', description: vscode.l10n.t('Korean') },
                { label: 'ar', description: vscode.l10n.t('Arabic') },
                { label: 'sv', description: vscode.l10n.t('Swedish') },
                { label: 'da', description: vscode.l10n.t('Danish') },
                { label: 'fi', description: vscode.l10n.t('Finnish') },
                { label: 'cs', description: vscode.l10n.t('Czech') },
                { label: 'ro', description: vscode.l10n.t('Romanian') },
            ];
            const selected = await vscode.window.showQuickPick(languages, {
                placeHolder: vscode.l10n.t('Select spell-check language')
            });
            if (!selected) return;

            const workspaceFolder = workspaceFolderOrWarn();
            if (!workspaceFolder) return;

            await editConfigOf(workspaceFolder, async (targetUri) => {
                const content = setSpellLanguage(await readConfigToEdit(targetUri), selected.label);
                await writeAndReload(targetUri, content,
                    vscode.l10n.t('Spell-check language set to "{0}". Reloading...', selected.label));
            });
        },
        /**
         * Open the config the core reads for this workspace, creating
         * `.languagecheck.yaml` when there is none. The config view then
         * marks what each key reaches, and a save reloads the checks.
         */
        [COMMANDS.editConfig]: async () => {
            const workspaceFolder = workspaceFolderOrWarn();
            if (!workspaceFolder) return;
            try {
                const existing = await configInEffect();
                const target = existing ?? await resolveConfigForEdit(workspaceFolder);
                if (!existing) await writeConfigText(target, NEW_CONFIG_TEXT);
                await vscode.window.showTextDocument(target);
            } catch (err) {
                showConfigUpdateError(err);
            }
        },
        [COMMANDS.manageEngines]: async () => {
            const workspaceFolder = workspaceFolderOrWarn();
            if (!workspaceFolder) return;

            await editConfigOf(workspaceFolder, async (targetUri) => {
                let content = await readConfigToEdit(targetUri);

                // Determine current language to show language-support hints
                const spellLang = spellLanguageOf(content);
                const isEnglish = spellLang.startsWith('en');

                // Engine definitions: key, label, description, language constraint
                const engines: { key: string; label: string; desc: string; englishOnly: boolean }[] = [
                    { key: 'harper', label: 'Harper', desc: vscode.l10n.t('Fast, local grammar/spelling'), englishOnly: true },
                    { key: 'languagetool', label: 'LanguageTool', desc: vscode.l10n.t('Server-based deep analysis'), englishOnly: false },
                    { key: 'vale', label: 'Vale', desc: vscode.l10n.t('Style linting with plugins'), englishOnly: false },
                    { key: 'proselint', label: 'Proselint', desc: vscode.l10n.t('English prose best practices'), englishOnly: true },
                ];

                // Build multi-select items with current state
                // Supports both bool shorthand (`harper: true`) and nested (`harper:\n  enabled: true`)
                const items: (vscode.QuickPickItem & { engineKey: string })[] = engines
                    .map(e => {
                        // harper defaults to true, others to false
                        const isOn = engineEnabled(content, e.key, e.key === 'harper');
                        const langNote = e.englishOnly && !isEnglish
                            ? ` $(warning) ${vscode.l10n.t('English only')}`
                            : '';
                        return {
                            label: e.label,
                            description: `${e.desc}${langNote}`,
                            picked: isOn,
                            engineKey: e.key,
                        };
                    });

                const selected = await vscode.window.showQuickPick(items, {
                    canPickMany: true,
                    placeHolder: vscode.l10n.t('Select engines to enable (language: {0})', spellLang),
                });
                if (!selected) return;

                const enabledKeys = new Set(selected.map(s => s.engineKey));

                for (const e of engines) {
                    content = setEngineEnabled(content, e.key, enabledKeys.has(e.key));
                }

                const names = selected.map(s => s.label).join(', ');
                await writeAndReload(targetUri, content, vscode.l10n.t('Engines updated: {0}. Reloading...', names));
            });
        },
        [COMMANDS.excludeCurrentFile]: async () => {
            const uri = vscode.window.activeTextEditor?.document.uri;
            if (uri?.scheme !== 'file') {
                vscode.window.showWarningMessage(vscode.l10n.t('Open a file to exclude it from checking.'));
                return;
            }
            const folder = vscode.workspace.getWorkspaceFolder(uri) ?? workspaceFolderOrWarn();
            if (!folder) return;
            const relative = path.relative(folder.uri.fsPath, uri.fsPath);
            if (relative.startsWith('..') || path.isAbsolute(relative)) {
                vscode.window.showWarningMessage(vscode.l10n.t('"{0}" is outside the workspace folder.', uri.fsPath));
                return;
            }
            // Patterns are workspace-relative globs with `/` separators.
            const pattern = globEscape(relative.split(path.sep).join('/'));

            await editConfigOf(folder, async (targetUri) => {
                const { content, alreadyExcluded } = addExclude(await readConfigToEdit(targetUri), pattern);
                if (alreadyExcluded) {
                    vscode.window.showInformationMessage(vscode.l10n.t('"{0}" is already excluded.', pattern));
                    return;
                }
                await writeAndReload(targetUri, content, vscode.l10n.t('Excluded "{0}". Reloading...', pattern));
            });
        },
        /** Add `patterns` to `exclude`, which keeps what it has. Says whether they are there now. */
        [COMMANDS.excludeFiles]: async (patterns: readonly string[]): Promise<boolean> => {
            const folder = workspaceFolderOrWarn();
            if (!folder) return false;
            return editConfigOf(folder, async (targetUri) => {
                const before = await readConfigToEdit(targetUri);
                let after = before;
                for (const pattern of patterns) after = addExclude(after, pattern).content;
                if (after !== before) await writeAndReload(targetUri, after, vscode.l10n.t('Excluded "{0}". Reloading...', patterns.join(', ')));
            });
        },
        /** Limit the check to `patterns`. Says whether that was done. */
        [COMMANDS.checkOnly]: async (patterns: readonly string[]): Promise<boolean> => {
            const folder = workspaceFolderOrWarn();
            if (!folder) return false;
            try {
                const targetUri = await resolveConfigForEdit(folder);
                const before = await readConfigToEdit(targetUri);
                const { include } = parseFileScope(before);
                const wanted = patterns.join(', ');
                if (include.length > 0) {
                    const replace = vscode.l10n.t('Replace');
                    const answer = await vscode.window.showWarningMessage(
                        vscode.l10n.t('Only check {0}?', wanted),
                        { modal: true, detail: vscode.l10n.t('This replaces what "include" lists now: {0}', include.join(', ')) },
                        replace,
                    );
                    if (answer !== replace) return false;
                }
                await writeAndReload(targetUri, setInclude(before, patterns), vscode.l10n.t('Only checking {0}. Reloading...', wanted));
                return true;
            } catch (err) {
                showConfigUpdateError(err);
                return false;
            }
        },
        [COMMANDS.skipLatexEnv]: (envName: string) =>
            appendToLatexList('skip_environments', envName,
                vscode.l10n.t('Added "{0}" to skip list. Rechecking...', envName)),
        [COMMANDS.hideLatexEnvHint]: (envName: string) =>
            appendToLatexList('prose_environments', envName,
                vscode.l10n.t('Hint hidden for "{0}". Checking continues.', envName)),
        [COMMANDS.skipLatexCommand]: (cmdName: string) =>
            appendToLatexList('skip_commands', cmdName,
                vscode.l10n.t('Added "{0}" to skip_commands. Rechecking...', cmdName)),
    } satisfies CommandHandlers;
}
