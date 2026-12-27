/**
 * A LanguageTool for tests: real HTTP on a real port, answers of the test's
 * choosing. A real server takes most of a minute to start, and these tests
 * should not need Docker. The core is a subprocess on this machine, so
 * 127.0.0.1 is reachable from it, and its own client, URL handling and
 * timeouts are all exercised.
 *
 * It serves the two endpoints the core uses: `GET /v2/languages`, which the
 * config probe asks, and `POST /v2/check`.
 */
import * as http from 'node:http';
import type { AddressInfo } from 'node:net';

/** What a rule found, as the parts of an answer the core reads. */
export interface FakeMatch {
    /** The text it is on. Every occurrence in the checked text is reported. */
    readonly text: string;
    readonly ruleId: string;
    readonly issueType: string;
    readonly replacements: readonly string[];
}

export interface FakeLanguageToolOptions {
    /** Listen here, or on any free port when absent. */
    readonly port?: number;
    /** `[code, longCode]` of each language served. */
    readonly languages?: readonly (readonly [string, string])[];
    /** What it finds. Nothing, by default. */
    readonly finds?: readonly FakeMatch[];
}

export interface FakeLanguageTool {
    readonly url: string;
    /** Every text checked, as a real one reads it: what was sent as markup left out or replaced. */
    readonly read: readonly string[];
    close(): Promise<void>;
}

/** The answer to one check: every occurrence of each thing to find, in UTF-16 units. */
function matchesIn(text: string, finds: readonly FakeMatch[]): unknown[] {
    const matches: unknown[] = [];
    for (const { text: found, ruleId, issueType, replacements } of finds) {
        for (let offset = text.indexOf(found); offset !== -1; offset = text.indexOf(found, offset + found.length)) {
            matches.push({
                message: `${ruleId} on ${found}`,
                offset,
                length: found.length,
                replacements: replacements.map(value => ({ value })),
                rule: { id: ruleId, issueType },
            });
        }
    }
    return matches;
}

/**
 * The text of a check, which comes as `text`, or as `data` where some of it is
 * markup. Offsets count the markup, so `whole` has it; `read` has what it is to be read as.
 */
function checkedText(form: URLSearchParams): { whole: string; read: string } {
    const data = form.get('data');
    if (data === null) {
        const text = form.get('text') ?? '';
        return { whole: text, read: text };
    }
    const { annotation } = JSON.parse(data) as { annotation: readonly { text?: string; markup?: string; interpretAs?: string }[] };
    return {
        whole: annotation.map(part => part.text ?? part.markup ?? '').join(''),
        read: annotation.map(part => part.text ?? part.interpretAs ?? '').join(''),
    };
}

export async function startFakeLanguageTool(options: FakeLanguageToolOptions = {}): Promise<FakeLanguageTool> {
    const { port = 0, languages = [['en', 'en-US']], finds = [] } = options;
    const texts: string[] = [];
    const server = http.createServer((request, response) => {
        response.setHeader('Content-Type', 'application/json');
        if (request.method === 'GET' && request.url?.startsWith('/v2/languages')) {
            response.end(JSON.stringify(languages.map(([code, longCode]) => ({ name: 'Test', code, longCode }))));
        } else if (request.method === 'POST' && request.url?.startsWith('/v2/check')) {
            const chunks: Buffer[] = [];
            request.on('data', (chunk: Buffer) => chunks.push(chunk));
            request.on('end', () => {
                const { whole, read } = checkedText(new URLSearchParams(Buffer.concat(chunks).toString('utf8')));
                texts.push(read);
                response.end(JSON.stringify({ matches: matchesIn(whole, finds) }));
            });
        } else {
            response.statusCode = 404;
            response.end('{}');
        }
    });
    await new Promise<void>(resolve => server.listen(port, '127.0.0.1', resolve));
    const { port: bound } = server.address() as AddressInfo;
    return {
        url: `http://127.0.0.1:${bound}`,
        read: texts,
        close: () => new Promise(resolve => {
            server.closeAllConnections();
            server.close(() => resolve());
        }),
    };
}

/** A port nothing listens on, for a server that is to come up there later. */
export async function freePort(): Promise<number> {
    const probe = await startFakeLanguageTool();
    await probe.close();
    return Number(new URL(probe.url).port);
}
