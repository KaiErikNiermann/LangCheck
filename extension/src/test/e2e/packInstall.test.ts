/**
 * The dictionary offer, from the squiggle to the words it changes.
 *
 * The parts either side of this are covered elsewhere and deliberately not
 * repeated: `packs::install` unit-tests what it refuses -- plain http, a host
 * off the allowlist, a lookalike host, a full disk, an unwritable
 * destination, and content that does not match its pin -- and the Hunspell
 * smoke workflow drives a real install through the CLI on three platforms.
 *
 * What only a running editor shows is the join: that the offer appears for a
 * language nothing can read, that answering it runs the install, that the
 * result is applied without a reload, and that a failure reaches the user with
 * the core's own reason rather than something vaguer.
 */
import { execFileSync } from 'child_process';
import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import * as assert from 'assert';
import * as vscode from 'vscode';

import { eventually, fixture, openInEditor, ourDiagnostics } from './helpers';
import { recordPrompts, recordWarnings } from './promptMemory';

const BUDGET_MS = 45_000;
/** As `extension.ts` builds them, through `vscode.l10n.t` with no bundle. */
const INSTALL = 'Install';
/** Harper reports this whatever happens to the Hebrew. */
const CONTROL = 'recieve';

/** Where `packs install` puts a pack when no directory is named. */
function packDirectory(): string {
    const data = process.env.XDG_DATA_HOME
        ?? path.join(os.homedir(), '.local', 'share');
    return path.join(data, 'language-check', 'dictionaries');
}

function hebrewPackPresent(): boolean {
    const dir = packDirectory();
    return fs.existsSync(path.join(dir, 'he_IL.dic'));
}

function noProvider(uri: vscode.Uri): vscode.Diagnostic | undefined {
    return ourDiagnostics(uri).find(d => d.code === 'languagecheck.no-provider');
}

function hasNoProvider(uri: vscode.Uri): boolean {
    return noProvider(uri) !== undefined;
}

/**
 * The Hebrew passage, as three words with the offsets they sit at.
 *
 * Hebrew renders right to left, so the first word appears at the visual right
 * of the line and the third at the visual left. A squiggle in the correct
 * place therefore looks misplaced to anyone reading the screen left to right,
 * which is exactly why these assert offsets and never appearance.
 */
const HEBREW = {
    first: 'שלום',
    second: 'עולם',
    /** The deliberate misspelling: shalom with the final mem doubled. */
    third: 'שלוםם',
};

function control(document: vscode.TextDocument): boolean {
    return ourDiagnostics(document.uri).some(
        d => document.getText(d.range).toLowerCase() === CONTROL,
    );
}

/** Whether the catalogue host can be reached, so a no-network run skips. */
function canReachCatalogue(): boolean {
    try {
        // eslint-disable-next-line sonarjs/no-os-command-from-path -- curl is the developer's own, resolved from PATH on purpose; argv is fixed
        execFileSync('curl', [
            '--silent', '--head', '--max-time', '8',
            'https://raw.githubusercontent.com',
        ], { stdio: 'ignore' });
        return true;
    } catch {
        return false;
    }
}

suite('installing a dictionary pack', () => {
    let document: vscode.TextDocument;

    suiteSetup(async function () {
        this.timeout(60_000);
        const extension = vscode.extensions.getExtension('KaiErikNiermann.language-check');
        assert.ok(extension);
        await extension.activate();
    });

    test('the offer appears, is answered, and the dictionary takes effect', async function () {
        this.timeout(300_000);
        // One test, not three, because the offer is raised once per session:
        // a first test that watched it appear would consume it, and a second
        // one waiting to answer it would wait forever. That is the suppression
        // working, so the flow is asserted as the single story it is.
        const prompts = recordPrompts(INSTALL);
        const warnings = recordWarnings();
        const errors: string[] = [];
        const originalError = vscode.window.showErrorMessage;
        (vscode.window as unknown as Record<string, unknown>).showErrorMessage =
            (message: string) => {
                errors.push(message);
                return Promise.resolve(undefined);
            };
        // Decided before anything is asserted. Installing a pack puts it on
        // the machine for good, so a second run of this suite starts with
        // Hebrew readable -- there is no unchecked-language report to wait
        // for, and waiting for one is what the run before this did until it
        // timed out. The install half is the story; without it there is no
        // test to run.
        if (hebrewPackPresent()) {
            console.log(
                `    (skipped: a Hebrew pack is already installed at ${packDirectory()}, `
                + 'so the before-and-after cannot be shown)',
            );
            this.skip();
        }
        const fetchable = canReachCatalogue();
        try {
            // Installed before the document opens: the offer is raised from
            // the check that opening triggers.
            document = await openInEditor(fixture('hebrew.md'));

            // Hunspell is enabled for Hebrew and has no dictionary, so the
            // passage reaches no engine and the core says so. That diagnostic
            // is what the offer is keyed on.
            const unchecked = await eventually(
                'the unchecked-language report',
                () => noProvider(document.uri),
                BUDGET_MS,
            );
            assert.ok(control(document), 'the rest of the document went unchecked too');

            // Where it sits, not merely that it exists. This passage is
            // Hebrew because a pragma says so, and the pragma is the thing to
            // change -- so that is what carries the report, not the prose.
            const text = document.getText();
            assert.strictEqual(
                document.getText(unchecked.range),
                'lang:he',
                'the unchecked-language report is not on the declaration',
            );
            const passageLine = document.positionAt(text.indexOf(HEBREW.first)).line;
            assert.notStrictEqual(
                unchecked.range.start.line,
                passageLine,
                'the prose was marked instead of the declaration that named it',
            );
            assert.ok(
                !ourDiagnostics(document.uri).some(
                    d => document.getText(d.range) === HEBREW.third,
                ),
                'the Hebrew was spell-checked with no dictionary installed',
            );

            const offers = await eventually(
                'an offer naming Hebrew',
                () => {
                    const found = prompts.forLanguage('he');
                    return found.length > 0 ? found : undefined;
                },
                BUDGET_MS,
            );
            assert.ok(
                offers[0]!.items.includes(INSTALL),
                `the offer must carry an install action, got: ${offers[0]!.items.join(', ')}`,
            );

            if (!fetchable) {
                // The pack is fetched from the network by design, and a
                // machine that already has it cannot show the change. The
                // offer half above is still worth asserting, so the test runs
                // that far and then declares itself pending.
                //
                // Pending rather than a quiet `return`: this used to report a
                // pass named "...and the dictionary takes effect" while the
                // install half had not run, which is the one thing a test
                // must never do.
                console.log(
                    `    (install half skipped: catalogue reachable=${canReachCatalogue()}, `
                    + `pack already present=${hebrewPackPresent()})`,
                );
                this.skip();
            }

            // The install runs as a subprocess and ends with a reinitialize,
            // so the assertion is on the document rather than on the process:
            // the passage stops being reported as unreadable while the rest
            // of the document goes on being checked.
            //
            // Whatever error the user is shown ends the wait: a download that
            // failed, or no CLI beside the server (built with
            // `cargo build --release --bin language-check`), would otherwise
            // be a four-minute timeout that says nothing about why.
            await eventually(
                'the Hebrew passage to become readable',
                () => {
                    assert.deepStrictEqual(errors, [], 'the install failed');
                    return !hasNoProvider(document.uri) && control(document) ? true : undefined;
                },
                240_000,
            );

            assert.ok(
                hebrewPackPresent(),
                `the pack is not on disk at ${packDirectory()}`,
            );

            // And the dictionary is being used, on the right word. `שלוםם`
            // is the doubled-mem misspelling and the only one in the passage:
            // a span that covered `שלום` or `עולם` would mean the offsets
            // were half what they should be, which is what a byte offset read
            // as a character index gives on two-byte text.
            const flagged = await eventually(
                'the misspelled Hebrew word to be reported',
                () => ourDiagnostics(document.uri).find(
                    d => (d.code as string) === 'hunspell.spelling',
                ),
                BUDGET_MS,
            );
            assert.strictEqual(
                document.getText(flagged.range),
                HEBREW.third,
                'the Hebrew squiggle is not on the misspelled word',
            );
            for (const spelled of [HEBREW.first, HEBREW.second]) {
                assert.ok(
                    !ourDiagnostics(document.uri).some(
                        d => document.getText(d.range) === spelled,
                    ),
                    `${spelled} is spelled correctly and was reported anyway`,
                );
            }
        } finally {
            prompts.restore();
            warnings.restore();
            (vscode.window as unknown as Record<string, unknown>)
                .showErrorMessage = originalError;
            // The pack is installed into the user's data directory, so the
            // test puts it back the way it found it.
            if (fetchable) {
                const dir = packDirectory();
                for (const name of ['he_IL.aff', 'he_IL.dic']) {
                    const file = path.join(dir, name);
                    if (fs.existsSync(file)) fs.unlinkSync(file);
                }
            }
        }
    });

    test('an install that cannot succeed says why, in the core\'s words', async function () {
        this.timeout(BUDGET_MS + 30_000);
        // Latin has no published download -- the pack is GPL and cannot be
        // redistributed here -- so this fails the same way offline as on, and
        // the message is the one worth showing: it names the config key that
        // is the way forward.
        const errors = recordWarnings();
        const shown: string[] = [];
        const originalError = vscode.window.showErrorMessage;
        (vscode.window as unknown as Record<string, unknown>).showErrorMessage =
            (message: string) => {
                shown.push(message);
                return Promise.resolve(undefined);
            };

        try {
            await vscode.commands.executeCommand('language-check.installPack', 'la');

            const reported = await eventually(
                'the failure to be reported',
                () => (shown.length > 0 ? shown.join(' | ') : undefined),
                BUDGET_MS,
            );
            assert.ok(
                /no download is published/.test(reported),
                `the core's reason was not passed through: ${reported}`,
            );
            assert.ok(
                /dictionary_paths/.test(reported),
                `the message does not say what to do instead: ${reported}`,
            );
        } finally {
            (vscode.window as unknown as Record<string, unknown>)
                .showErrorMessage = originalError;
            errors.restore();
        }
    });

    test('an install that cannot write says where, and leaves nothing behind', async function () {
        this.timeout(BUDGET_MS + 30_000);
        // A file where the folder for the download goes, so no network is needed.
        const blocked = path.join(packDirectory(), '.he_IL.incoming');
        fs.mkdirSync(packDirectory(), { recursive: true });
        assert.ok(!fs.existsSync(blocked), `${blocked} is there already`);
        fs.writeFileSync(blocked, '');
        const shown: string[] = [];
        const originalError = vscode.window.showErrorMessage;
        (vscode.window as unknown as Record<string, unknown>).showErrorMessage =
            (message: string) => {
                shown.push(message);
                return Promise.resolve(undefined);
            };
        try {
            await vscode.commands.executeCommand('language-check.installPack', 'he');
            const reported = await eventually(
                'the failure to be reported',
                () => (shown.length > 0 ? shown.join(' | ') : undefined),
                BUDGET_MS,
            );
            assert.ok(reported.includes(`cannot write to ${blocked}`), reported);
            assert.ok(!hebrewPackPresent());
        } finally {
            (vscode.window as unknown as Record<string, unknown>)
                .showErrorMessage = originalError;
            fs.rmSync(blocked, { force: true });
        }
    });

    test('a wait for a busy server shows while the install runs', async function () {
        this.timeout(BUDGET_MS * 3);
        // A script stands in for the command line, which can only be made to
        // wait by a server that turns it away.
        if (process.platform === 'win32') this.skip();
        const extension = vscode.extensions.getExtension('KaiErikNiermann.language-check');
        assert.ok(extension);
        const target = path.join(extension.extensionPath, '..', 'rust-core', 'target');
        const server = ['release', 'debug'].map(profile => path.join(target, profile, 'language-check-server')).find(file => fs.existsSync(file));
        assert.ok(server);
        const folder = fs.mkdtempSync(path.join(os.tmpdir(), 'lang-check-busy-'));
        fs.symlinkSync(fs.realpathSync(server), path.join(folder, 'language-check-server'));
        const asked = path.join(folder, 'asked');
        fs.writeFileSync(
            path.join(folder, 'language-check'),
            `#!/bin/sh\necho "$@" > '${asked}'\necho 'Installing into there'\necho 'waiting: the server is busy, trying again in 2 s' >&2\nsleep 2\necho 'Installed 5 entries.'\n`,
            { mode: 0o755 },
        );

        const shown: string[] = [];
        const original = vscode.window.withProgress;
        const recording: typeof vscode.window.withProgress = (options, task) => original(options, (progress, token) => task({
            report: value => {
                const { message } = value as { message?: string };
                if (message) shown.push(message);
                progress.report(value);
            },
        }, token));
        (vscode.window as unknown as Record<string, unknown>).withProgress = recording;
        const told = recordPrompts();
        const settings = vscode.workspace.getConfiguration('languageCheck');
        try {
            await settings.update('core.binaryPath', path.join(folder, 'language-check-server'), vscode.ConfigurationTarget.Global);
            // Until the core is the one beside the script, the real command line answers.
            await eventually('the script to be run', async () => {
                await vscode.commands.executeCommand('language-check.installPack', 'la');
                return fs.existsSync(asked) || undefined;
            }, BUDGET_MS, 1_000);
            assert.strictEqual(fs.readFileSync(asked, 'utf8').trim(), 'packs install la');
            assert.deepStrictEqual(shown.filter(message => message.includes('busy')), ['the server is busy, trying again in 2 s']);
            assert.ok(told.seen.some(({ message }) => message.startsWith('Installed the la')), JSON.stringify(told.seen));
        } finally {
            told.restore();
            (vscode.window as unknown as Record<string, unknown>).withProgress = original;
            await settings.update('core.binaryPath', undefined, vscode.ConfigurationTarget.Global);
            fs.rmSync(folder, { recursive: true, force: true });
        }
    });

    test('an implausible language tag is refused before anything is spawned', async function () {
        this.timeout(BUDGET_MS);
        // The tag reaches a subprocess argument, so it is checked first. A
        // value that is not a tag must not become one.
        const shown: string[] = [];
        const originalError = vscode.window.showErrorMessage;
        (vscode.window as unknown as Record<string, unknown>).showErrorMessage =
            (message: string) => {
                shown.push(message);
                return Promise.resolve(undefined);
            };
        try {
            await vscode.commands.executeCommand(
                'language-check.installPack',
                '../../etc/passwd',
            );
            await new Promise(resolve => setTimeout(resolve, 2_000));
            assert.deepStrictEqual(shown, [], 'an implausible tag reached the installer');
        } finally {
            (vscode.window as unknown as Record<string, unknown>)
                .showErrorMessage = originalError;
        }
    });
});
