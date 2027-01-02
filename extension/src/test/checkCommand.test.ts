/** What Check Document says when it is done. */
import { afterEach, expect, it } from 'vitest';

import { CheckResults } from '../checking/results';
import { checkCommands, type CheckCommandDeps } from '../commands/check';
import { COMMANDS } from '../commands/ids';
import { uriKey } from '../shared/documents';
import { textDocument } from './editedDocument';
import { __calls, window } from './__mocks__/vscode';

afterEach(() => { window.activeTextEditor = undefined; });

/** What is said after a check that finds `found`, of a file that `rejectedBy` leaves out. */
async function said(found: number, rejectedBy?: string): Promise<string[]> {
    const document = textDocument('We recieve mail.');
    const results = new CheckResults();
    if (rejectedBy !== undefined) results.rejectedBy.set(uriKey(document.uri), rejectedBy);
    window.activeTextEditor = { document };
    const before = __calls.length;
    await checkCommands({ results, checker: { check: () => Promise.resolve(found) } } as unknown as CheckCommandDeps)[COMMANDS.checkDocument]();
    return __calls.slice(before);
}

it('names the config key that leaves the file out, and does not call it free of issues', async () => {
    expect(await said(0, 'include')).toEqual([expect.stringContaining('in the config leaves it out.')]);
    expect(await said(0)).toEqual([expect.stringContaining('No language issues found.')]);
    expect(await said(2)).toEqual([expect.stringContaining('issue(s)')]);
});
