import * as fs from 'fs';
import * as path from 'path';
import { expect, it } from 'vitest';

import { ENGINES } from '../core/engines';

interface EngineSchema {
    readonly properties: Readonly<Record<string, { readonly default?: unknown }>>;
}

it('the Inspector lists every engine the config can switch on, with its default', () => {
    // The schema is generated from the core's own config types.
    const file = path.join(__dirname, '../../schemas/languagecheck.schema.json');
    const schema = JSON.parse(fs.readFileSync(file, 'utf8')) as { definitions: { EngineConfig: EngineSchema } };
    const inCore = Object.entries(schema.definitions.EngineConfig.properties).flatMap(([name, { default: value }]) =>
        typeof value === 'object' && value !== null && 'enabled' in value ? [[name, value.enabled]] : []);
    expect(inCore).not.toEqual([]);
    expect(Object.fromEntries(ENGINES.map(e => [e.name, e.enabledByDefault]))).toEqual(Object.fromEntries(inCore));
});
