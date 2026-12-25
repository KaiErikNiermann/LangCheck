/**
 * What the documentation says about the extension's settings and commands, held
 * to package.json.
 */
import * as fs from 'fs';
import * as path from 'path';
import { describe, expect, it } from 'vitest';

const repo = path.resolve(__dirname, '../../..');
const read = (file: string) => fs.readFileSync(path.join(repo, file), 'utf8').replace(/\r\n/g, '\n');

const README = 'extension/README.md';
const BEGIN = '<!-- settings: generated from package.json by documentation.test.ts -->\n';
const END = '<!-- settings: end -->';

interface Setting { readonly default: unknown; readonly description: string }
interface Command { readonly title: string; readonly category?: string }
interface Manifest {
    readonly contributes: {
        readonly commands: readonly Command[];
        readonly configuration: { readonly properties: Readonly<Record<string, Setting>> };
    };
}

const { commands, configuration } = (JSON.parse(read('extension/package.json')) as Manifest).contributes;
const english = JSON.parse(read('extension/package.nls.json')) as Record<string, string>;
/** A manifest string, which is `%key%` for one that is translated. */
const text = (value: string) => value.replace(/^%(.*)%$/, (_, key: string) => english[key] ?? value);

const titles = commands.map(({ title, category }) => (category === undefined ? '' : `${text(category)}: `) + text(title));

function settingsTable(): string {
    const rows = Object.entries(configuration.properties).map(([id, setting]) => {
        const value = setting.default === '' ? 'none' : `\`${typeof setting.default === 'string' ? setting.default : JSON.stringify(setting.default)}\``;
        return `| \`${id}\` | ${value} | ${text(setting.description).replaceAll('|', '\\|')} |\n`;
    });
    return `\n| Setting | Default | Description |\n|---------|---------|-------------|\n${rows.join('')}\n`;
}

/** Every English page, by its path in the repository. */
function pages(): string[] {
    const inDocs = ['docs', 'docs/guide', 'docs/reference', 'docs/advanced', 'docs/web']
        .flatMap(folder => fs.readdirSync(path.join(repo, folder)).map(name => `${folder}/${name}`));
    return ['README.md', 'CONTRIBUTING.md', README, 'web/README.md', ...inDocs].filter(name => name.endsWith('.md'));
}

describe(README, () => {
    it('has the settings of package.json', () => {
        const page = read(README);
        const from = page.indexOf(BEGIN) + BEGIN.length;
        const to = page.indexOf(END);
        expect(from).toBeGreaterThanOrEqual(BEGIN.length);
        expect(to).toBeGreaterThanOrEqual(from);
        if (process.env['LANGCHECK_UPDATE_README'] !== undefined) {
            fs.writeFileSync(path.join(repo, README), page.slice(0, from) + settingsTable() + page.slice(to));
            return;
        }
        expect(page.slice(from, to), 'stale: run `pnpm run gen:readme`').toBe(settingsTable());
    });

    it('describes each command, and no other', () => {
        const rows = [...read(README).matchAll(/^\| `(Language Check: [^`]+)` \|/gm)].map(match => match[1]);
        expect(rows).toHaveLength(titles.length);
        expect(new Set(rows)).toEqual(new Set(titles));
    });
});

describe('every page', () => {
    it('names commands and settings that exist', () => {
        const settings = Object.keys(configuration.properties);
        const unknown = pages().flatMap(page => {
            const content = read(page);
            const named = [...content.matchAll(/(?:`|\*\*)(Language Check: [^`*]+)(?:`|\*\*)/g)].map(match => match[1]!);
            // A section of the settings may be named too, as `languageCheck.names.*`.
            const ids = [...content.matchAll(/\blanguageCheck(?:\.[A-Za-z]+)+/g)].map(match => match[0]);
            return [
                ...named.filter(title => !titles.includes(title)),
                ...ids.filter(id => !settings.some(setting => setting === id || setting.startsWith(`${id}.`))),
            ].map(name => `${page}: ${name}`);
        });
        expect(unknown).toEqual([]);
    });
});
