import * as vscode from 'vscode';
import { afterEach, describe, expect, it, vi } from 'vitest';

import type { CoreTransport } from '../core/transport';
import type { ExtendedDiagnostic } from '../diagnostics/diagnostic';
import { ignoreFindings } from '../diagnostics/ignore';

const document = { offsetAt: () => 0, getText: () => 'text' } as unknown as vscode.TextDocument;
const finding = { message: 'm', range: new vscode.Range(0, 0, 0, 1), coreStartByte: 0, coreEndByte: 1 } as unknown as ExtendedDiagnostic;

describe('ignoreFindings', () => {
    afterEach(() => { vi.restoreAllMocks(); });

    it.each([
        ['says nothing when they were saved', {}, 0],
        ['says once that they were not', { error: { message: 'disk full' } }, 1],
    ])('%s', async (_, response, warnings) => {
        const warn = vi.spyOn(vscode.window, 'showWarningMessage');
        const sendRequest = vi.fn(() => Promise.resolve(response));
        await ignoreFindings({ sendRequest } as unknown as CoreTransport, [finding, finding], document, 'text');
        expect(sendRequest).toHaveBeenCalledTimes(2);
        expect(warn).toHaveBeenCalledTimes(warnings);
        if (warnings > 0) expect(String(warn.mock.calls[0]?.[0])).toContain('disk full');
    });
});
