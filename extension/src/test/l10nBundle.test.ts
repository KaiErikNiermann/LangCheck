/**
 * The translation bundle holds what the extension says, no more and no less.
 *
 * VS Code shows a message that is missing from it in English, without a word.
 * scripts/check-l10n-keys.sh holds the translations to the bundle.
 */
import * as fs from 'node:fs';
import * as path from 'node:path';

import { expect, it } from 'vitest';
import { parse } from 'yaml';

const ROOT = path.join(__dirname, '../..');

/** The literals given to `l10n.t` in the source, tests aside. */
function said(): Set<string> {
    const messages = new Set<string>();
    for (const file of fs.readdirSync(path.join(ROOT, 'src'), { recursive: true, encoding: 'utf8' })) {
        if (!file.endsWith('.ts') || file.startsWith('test')) continue;
        const text = fs.readFileSync(path.join(ROOT, 'src', file), 'utf8');
        for (const [, single, double] of text.matchAll(/l10n\.t\(\s*(?:'((?:[^'\\]|\\.)*)'|("(?:[^"\\]|\\.)*"))/gu)) {
            messages.add(double === undefined ? (single ?? '').replaceAll(/\\(.)/gu, '$1') : String(parse(double)));
        }
    }
    return messages;
}

it('has every message that is shown, and none that is not', () => {
    const bundle = JSON.parse(fs.readFileSync(path.join(ROOT, 'l10n/bundle.l10n.json'), 'utf8')) as Record<string, string>;
    const sorted = (keys: Iterable<string>) => [...keys].sort((a, b) => a.localeCompare(b));
    const messages = said();
    expect(messages.size).toBeGreaterThan(100);
    expect(sorted(Object.keys(bundle))).toEqual(sorted(messages));
});
