import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import { isOnPath } from '../core/onPath';

describe('isOnPath', () => {
    let dir: string;
    beforeEach(() => { dir = fs.mkdtempSync(path.join(os.tmpdir(), 'on-path-')); });
    afterEach(() => { fs.rmSync(dir, { recursive: true, force: true }); });

    const install = (name: string, mode = 0o755) => fs.writeFileSync(path.join(dir, name), '', { mode });

    it('finds an executable in any PATH entry, and nothing else', () => {
        install('vale');
        const env = { PATH: ['/nonexistent', '', dir].join(':') };
        expect(isOnPath('vale', env, 'linux')).toBe(true);
        expect(isOnPath('proselint', env, 'linux')).toBe(false);
        expect(isOnPath('vale', {}, 'linux')).toBe(false);
    });

    it('does not take a directory or a file that cannot be run', () => {
        fs.mkdirSync(path.join(dir, 'vale'));
        install('proselint', 0o644);
        expect(isOnPath('vale', { PATH: dir }, 'linux')).toBe(false);
        expect(isOnPath('proselint', { PATH: dir }, 'linux')).toBe(false);
    });

    it('goes by the file extension on Windows', () => {
        install('vale.exe');
        install('proselint.CMD');
        install('hunspell.txt');
        const env = { PATH: `C:\\nowhere;${dir}`, PATHEXT: '.COM;.EXE;.exe;.CMD' };
        expect(isOnPath('vale', env, 'win32')).toBe(true);
        expect(isOnPath('proselint', env, 'win32')).toBe(true);
        expect(isOnPath('hunspell', env, 'win32')).toBe(false);
    });
});
