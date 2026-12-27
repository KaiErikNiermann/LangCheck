/**
 * A core that dies on its own and is restarted by its client: what that does to
 * the check it was running, and to the checks asked for before the new process
 * has been initialized. The client, CoreService and Checker are the real ones;
 * only the process is played.
 */
import * as cp from 'child_process';
import { EventEmitter } from 'events';
import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type * as vscode from 'vscode';

import { Checker, type CheckerDeps } from '../checking/checker';
import { CheckResults } from '../checking/results';
import { CoreService } from '../core/coreService';
import { languagecheck } from '../proto/checker';
import type { Logger } from '../shared/logger';
import type { TraceLogger } from '../shared/trace';
import type { InspectorLog } from '../ui/inspectorLog';
import type { StatusBars } from '../ui/statusBars';
import { ExtensionMode, Position, Uri, __workspace, window, workspace } from './__mocks__/vscode';

vi.mock('child_process');
vi.mock('../core/binary', () => ({ resolveBinaryPath: () => '/core' }));

/** One played core process: what it was sent, and a way to answer or kill it. */
function playedProcess() {
    const requests: languagecheck.Request[] = [];
    const stdout = new EventEmitter();
    let length = true;
    const stdin = Object.assign(new EventEmitter(), {
        write(data: Uint8Array) {
            // The client writes a length, then the message.
            if (!length) requests.push(languagecheck.Request.decode(data));
            length = !length;
        },
    });
    const process = Object.assign(new EventEmitter(), { stdin, stdout, kill: vi.fn() });
    const answer = (request: languagecheck.Request, body: languagecheck.Response.$Properties) => {
        const data = languagecheck.Response.encode({ ...body, id: request.id }).finish();
        const frame = Buffer.alloc(4);
        frame.writeUInt32BE(data.length, 0);
        stdout.emit('data', Buffer.concat([frame, data]));
    };
    const kinds = () => requests.map(r => (['initialize', 'getMetadata', 'checkProse'] as const).find(k => r[k] != null));
    return { process, requests, answer, kinds, die: () => process.emit('exit', 139) };
}

type Played = ReturnType<typeof playedProcess>;

/** Answer the Initialize of `core`, and the metadata request that follows it. */
async function initialized(core: Played) {
    await vi.advanceTimersByTimeAsync(0);
    core.answer(core.requests.find(r => r.initialize != null)!, { ok: {} });
    await vi.advanceTimersByTimeAsync(0);
    core.answer(core.requests.find(r => r.getMetadata != null)!, { getMetadata: {} });
    await vi.advanceTimersByTimeAsync(0);
}

const document = {
    uri: Uri.file('/w/a.md'), fileName: '/w/a.md', languageId: 'markdown', version: 1,
    getText: () => 'teh', positionAt: (offset: number) => new Position(0, offset),
} as unknown as vscode.TextDocument;

const nothing = () => undefined;

async function booted() {
    const spawned: Played[] = [];
    vi.mocked(cp.spawn).mockImplementation(() => {
        const next = playedProcess();
        spawned.push(next);
        return next.process as unknown as cp.ChildProcess;
    });
    const hooks = { booted: vi.fn(), replaced: vi.fn(), initialized: vi.fn(), wordListProblems: vi.fn() };
    const log = { debug: nothing, info: nothing, warn: nothing, error: nothing, core: nothing } as unknown as Logger;
    const core = new CoreService(
        { extensionMode: ExtensionMode.Test, extensionPath: os.tmpdir() } as never, log,
        { push: nothing } as unknown as InspectorLog, { setChecking: nothing } as unknown as StatusBars,
        { logEvent: nothing, logRequest: nothing, logResponse: nothing } as unknown as TraceLogger, hooks,
    );
    const boot = core.boot();
    await initialized(spawned[0]!);
    await boot;
    const checker = new Checker({
        core, log, results: new CheckResults(),
        store: { publishCheck: nothing, notify: nothing },
        suppression: { words: new Set<string>(), rules: new Set<string>() },
        statusBars: { setChecking: nothing, updateInsights: nothing, updateHealth: nothing },
        inspectorLog: { push: nothing },
        observer: { checkRecorded: nothing, healthUpdated: nothing, diagnosticsPublished: nothing },
        languageToolRestartable: () => false,
    } as unknown as CheckerDeps);
    return { core, checker, hooks, spawned };
}

describe('a core that crashes and is restarted', () => {
    beforeEach(() => {
        vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
        const folder = fs.mkdtempSync(path.join(os.tmpdir(), 'lc-crash-'));
        __workspace.folders = [{ uri: Uri.file(folder), name: 'workspace', index: 0 }];
        (workspace.textDocuments as unknown[]).push(document);
    });

    afterEach(() => {
        vi.useRealTimers();
        vi.restoreAllMocks();
        __workspace.folders = undefined;
        workspace.textDocuments.length = 0;
    });

    it('keeps the check it cut off for later, without an error toast', async () => {
        const { checker, spawned } = await booted();
        const shown = vi.spyOn(window, 'showErrorMessage');
        const check = checker.check(document);
        await vi.advanceTimersByTimeAsync(0);
        spawned[0]!.die();
        expect(await check).toBe(-1);
        expect(shown).not.toHaveBeenCalled();
        expect(checker.takeCutOff()).toEqual([document]);
    });

    it('reports a text that brings the core down a second time, and does not keep it', async () => {
        const { checker, spawned } = await booted();
        const shown = vi.spyOn(window, 'showErrorMessage');
        const first = checker.check(document);
        await vi.advanceTimersByTimeAsync(0);
        spawned[0]!.die();
        await first;
        checker.takeCutOff();
        await vi.advanceTimersByTimeAsync(1000);
        await initialized(spawned[1]!);
        const second = checker.check(document);
        await vi.advanceTimersByTimeAsync(0);
        spawned[1]!.die();
        await second;
        expect(shown).toHaveBeenCalledExactlyOnceWith('Failed to communicate with language-check core: Error: Process exited unexpectedly');
        expect(checker.takeCutOff()).toEqual([]);
        expect(checker.keepsCrashing(document)).toBe(true);
    });

    it('is not ready from the crash until the new Initialize returns', async () => {
        const { core, hooks, spawned } = await booted();
        expect(core.ready()).toBeDefined();
        spawned[0]!.die();
        expect(core.ready()).toBeUndefined();
        await vi.advanceTimersByTimeAsync(1000);
        expect(core.ready()).toBeUndefined();
        await initialized(spawned[1]!);
        expect(core.ready()).toBeDefined();
        // What is on screen came from the dead core, as after a restart by command.
        expect(hooks.replaced).toHaveBeenCalledOnce();
    });

    it('is sent no check before its Initialize returns', async () => {
        const { checker, spawned } = await booted();
        spawned[0]!.die();
        // Between the death and the new process, then before Initialize answers.
        void checker.check(document);
        await vi.advanceTimersByTimeAsync(1000);
        void checker.check(document);
        await vi.advanceTimersByTimeAsync(0);
        expect(spawned[0]!.kinds()).not.toContain('checkProse');
        expect(spawned[1]!.kinds()).not.toContain('checkProse');
        expect(checker.takeCutOff()).toEqual([document]);
    });

    it('still takes checks after an Initialize that failed for another reason', async () => {
        const { core, checker, spawned } = await booted();
        const again = expect(core.initialize()).rejects.toThrow('timed out');
        await vi.advanceTimersByTimeAsync(120_001);
        await again;
        void checker.check(document);
        await vi.advanceTimersByTimeAsync(0);
        expect(spawned[0]!.kinds()).toContain('checkProse');
    });
});
