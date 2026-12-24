import { statSync } from 'node:fs';
import { expect, it } from 'vitest';

import manifest from '../../package.json';

it('keeps the icon under the size the Marketplace refuses', () => {
    // It turned down 0.8.0 for an icon over 1024 KB, after the release was out.
    expect(statSync(manifest.icon).size).toBeLessThan(1024 * 1024);
});
