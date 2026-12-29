/** The dialog's folder tree: which rows it lists, and which files each stands for. */
import { expect, test } from 'vitest';

import { folderTree, treeRows } from '../ui/webviews/fileTree';

const PATHS = ['b.md', 'docs/z.md', 'docs/deep/10.md', 'docs/deep/9.md', 'a.md', 'docs.md'];

test('folders come first, and stand for every file below them', () => {
    const rows = treeRows(folderTree(PATHS, 'All files'), () => true);
    expect(rows.map(row => [row.level, row.key, row.files.length])).toEqual([
        [1, '', 6],
        [2, 'docs/', 3],
        [3, 'docs/deep/', 2],
        [4, 'docs/deep/9.md', 1],
        [4, 'docs/deep/10.md', 1],
        [3, 'docs/z.md', 1],
        [2, 'a.md', 1],
        [2, 'b.md', 1],
        [2, 'docs.md', 1],
    ]);
    expect(rows[0]?.name).toBe('All files');
    expect(rows[1]?.files).toEqual(['docs/deep/9.md', 'docs/deep/10.md', 'docs/z.md']);
});

test('a closed folder is one row that still stands for all of its files', () => {
    const rows = treeRows(folderTree(PATHS, 'All files'), key => key !== 'docs/');
    expect(rows.map(row => row.key)).toEqual(['', 'docs/', 'a.md', 'b.md', 'docs.md']);
    expect(rows[1]).toMatchObject({ open: false, files: { length: 3 } });
    expect(rows[2]?.open).toBeUndefined();
});
