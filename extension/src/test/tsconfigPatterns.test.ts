/**
 * What tsconfig selects for generated include and exclude patterns.
 *
 * TypeScript's own matcher answers, and the answers are kept in a file that
 * `rust-core/tests/tsconfig_patterns.rs` holds the core to. After a change here,
 * write it anew with `LANGCHECK_UPDATE_PATTERNS=1 pnpm exec vitest run tsconfigPatterns`.
 */
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';

import * as fc from 'fast-check';
import * as ts from 'typescript';
import { afterAll, expect, test } from 'vitest';

const TABLE = path.join(__dirname, '../../../rust-core/tests/fixtures/tsconfig_patterns.json');

const FILES = [
    'README.md', 'main.typ', 'docs.typ', '.hidden.typ',
    'docs/a.typ', 'docs/b.md', 'docs/.draft.typ', 'docs/docs/a.typ', 'docs/deep/er/c.typ', 'docs/.cache/d.typ',
    'notes/a.typ', 'notes/deep/b.md', 'with space/a.typ', 'v1.0/a.typ',
];

const root = fs.mkdtempSync(path.join(os.tmpdir(), 'patterns-'));
for (const file of FILES) {
    fs.mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
    fs.writeFileSync(path.join(root, file), '');
}
afterAll(() => { fs.rmSync(root, { recursive: true }); });

/** The places in {@link FILES} of what tsconfig selects. */
function selected(include: string[], exclude: string[]): number[] {
    return ts.sys.readDirectory(root, ['.typ', '.md'], exclude, include.length > 0 ? include : undefined)
        .map(file => FILES.indexOf(path.relative(root, file).split(path.sep).join('/')))
        .sort((a, b) => a - b);
}

/** `segment` as it is, or with a wildcard in it that still matches it. */
const written = (segment: string): fc.Arbitrary<string> => fc.oneof(
    { weight: 4, arbitrary: fc.constant(segment) },
    fc.constant('*'),
    fc.constant('**'),
    fc.constant(`${segment.slice(0, 1)}*`),
    fc.constant(`?${segment.slice(1)}`),
    fc.constant(`*${path.extname(segment) || segment.slice(-1)}`),
    fc.constant(`**${path.extname(segment) || segment.slice(-1)}`),
);

/** A pattern written from the path of a file there is, so that most of them select a part. */
const pattern = fc.constantFrom(...FILES).chain(file => {
    const segments = file.split('/');
    return fc.record({
        length: fc.integer({ min: 1, max: segments.length }),
        written: fc.tuple(...segments.map(s => written(s))),
        lead: fc.constantFrom('', '', './'),
        separator: fc.constantFrom('/', '/', '/', '//'),
        end: fc.constantFrom('', '', '', '/'),
    }).map(({ length, written: parts, lead, separator, end }) => lead + parts.slice(0, length).join(separator) + end);
});

const lists = fc.oneof(
    pattern.map(p => ({ include: [p], exclude: [] as string[] })),
    pattern.map(p => ({ include: [] as string[], exclude: [p] })),
    fc.record({
        include: fc.array(pattern, { minLength: 1, maxLength: 2 }),
        exclude: fc.array(pattern, { minLength: 1, maxLength: 2 }),
    }),
);

test('the table the core is held to is what tsconfig selects', async () => {
    const sample = await fc.sample(lists, { seed: 1, numRuns: 1500 });
    const cases = new Map(sample.map(c => [JSON.stringify(c), c]));
    const rows = [...cases.values()].map(({ include, exclude }) =>
        JSON.stringify({ include, exclude, selected: selected(include, exclude) }));
    const table = `{"files": ${JSON.stringify(FILES)},\n"cases": [\n${rows.join(',\n')}\n]}\n`;
    if (process.env.LANGCHECK_UPDATE_PATTERNS) fs.writeFileSync(TABLE, table);
    expect(fs.readFileSync(TABLE, 'utf8')).toBe(table);
});
