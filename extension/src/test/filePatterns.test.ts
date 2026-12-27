/** The panel's reading of patterns, against what the core answers for the same ones. */
import * as fs from 'node:fs';
import * as path from 'node:path';

import { expect, test } from 'vitest';

import { filePattern, globEscape, hasWildcard } from '../config/filePatterns';

const { files, patterns } = JSON.parse(
    fs.readFileSync(path.join(__dirname, '../../../rust-core/tests/fixtures/pattern_matches.json'), 'utf8'),
) as { files: string[]; patterns: Record<string, number[] | null> };

test('every pattern selects what it selects in include', () => {
    const wrong = Object.entries(patterns).flatMap(([pattern, places]) => {
        const matches = filePattern(pattern);
        const ours = matches ? files.filter(file => matches(file)) : null;
        const core = places?.map(place => files[place]) ?? null;
        return JSON.stringify(ours) === JSON.stringify(core) ? [] : [{ pattern, core, ours }];
    });
    expect(wrong).toEqual([]);
    expect(Object.keys(patterns).length).toBeGreaterThan(400);
});

test('an escaped name selects that file alone', () => {
    for (const file of files) {
        const matches = filePattern(globEscape(file));
        expect(files.filter(other => matches?.(other))).toEqual([file]);
    }
});

test('a value is a pattern when it has a wildcard, and a part of a path otherwise', () => {
    expect(['./docs/**.typ', '*.md', 'a?.md', '*.{md,typ}'].every(value => hasWildcard(value))).toBe(true);
    expect(['drafts', './docs', 'a[1].md', 'docs/a.typ'].some(value => hasWildcard(value))).toBe(false);
});
