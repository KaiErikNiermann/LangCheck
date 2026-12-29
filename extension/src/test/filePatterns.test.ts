/** The panel's reading of patterns, against what the core answers for the same ones. */
import * as fs from 'node:fs';
import * as path from 'node:path';

import * as fc from 'fast-check';
import { expect, test } from 'vitest';

import { excludesFor, filePattern, globEscape, hasWildcard } from '../config/filePatterns';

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

test('what is left out becomes patterns for just that, with one for a whole folder', () => {
    const all = ['a.md', 'drafts/1.md', 'drafts/2.md', 'drafts/old/3.md', 'docs/x[1].md', 'docs/y.md', 'one/z.md'];
    const out = (...paths: string[]) => excludesFor(new Set(paths), all);
    expect(out('drafts/1.md', 'drafts/2.md', 'drafts/old/3.md', 'docs/x[1].md')).toEqual(['docs/x[[]1[]].md', 'drafts']);
    expect(out('drafts/1.md')).toEqual(['drafts/1.md']);
    // The only file of a folder says nothing about files that come later.
    expect(out('one/z.md')).toEqual(['one/z.md']);
    expect(out()).toEqual([]);
    expect(out('gone.md')).toEqual([]);

    const name = fc.constantFrom('a', 'b', 'c [1]', 'd{x}', 'e*');
    const file = fc.tuple(fc.array(name, { maxLength: 3 }), name).map(([folders, last]) => [...folders, `${last}.md`].join('/'));
    const chosen = fc.uniqueArray(fc.tuple(file, fc.boolean()), { selector: ([path]) => path, maxLength: 20 });
    fc.assert(fc.property(chosen, picks => {
        const paths = picks.map(([path]) => path);
        const left = picks.flatMap(([path, isOut]) => (isOut ? [path] : []));
        const matchers = excludesFor(new Set(left), paths).map(pattern => filePattern(pattern));
        expect(paths.filter(path => matchers.some(matches => matches?.(path)))).toEqual(left);
    }), { numRuns: 1000 });
});

test('a value is a pattern when it has a wildcard, and a part of a path otherwise', () => {
    expect(['./docs/**.typ', '*.md', 'a?.md', '*.{md,typ}'].every(value => hasWildcard(value))).toBe(true);
    expect(['drafts', './docs', 'a[1].md', 'docs/a.typ'].some(value => hasWildcard(value))).toBe(false);
});
