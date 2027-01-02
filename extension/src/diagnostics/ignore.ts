/** Asking the core to ignore findings, and saying so when it could not keep them. */
import * as vscode from 'vscode';

import type { CoreTransport } from '../core/transport';
import { ignoreRequest, type ExtendedDiagnostic } from './diagnostic';

/**
 * Ignores `diagnostics`, found in `text`. The core answers with an error when it
 * could not save one: that one is ignored until the core ends, which the user is
 * told once however many there were.
 */
export async function ignoreFindings(
    client: CoreTransport,
    diagnostics: readonly ExtendedDiagnostic[],
    document: vscode.TextDocument,
    text: string,
): Promise<void> {
    let unsaved: string | undefined;
    for (const diagnostic of diagnostics) {
        const response = await client.sendRequest(ignoreRequest(diagnostic, document, text));
        unsaved ??= response.error?.message ?? undefined;
    }
    if (unsaved !== undefined) {
        vscode.window.showWarningMessage(vscode.l10n.t('Ignored for this session only: {0}', unsaved));
    }
}
