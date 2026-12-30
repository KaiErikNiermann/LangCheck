import { window } from 'vscode';
import { describe, expect, it, vi } from 'vitest';

import { showConfigUpdateError } from '../config/file';
import { errorMessage } from '../shared/errors';

describe('errorMessage', () => {
    it.each([
        [new Error('no such file'), 'no such file'],
        [new TypeError('not a list'), 'not a list'],
        ['a plain string', 'a plain string'],
        [undefined, 'undefined'],
        [404, '404'],
    ])('says %j as %j', (thrown, said) => {
        expect(errorMessage(thrown)).toBe(said);
    });
});

it('a config that could not be written is said without the kind of error', () => {
    const shown = vi.spyOn(window, 'showErrorMessage');
    showConfigUpdateError(new Error('EACCES: permission denied'));
    expect(shown).toHaveBeenLastCalledWith('Failed to update config: EACCES: permission denied');
});
