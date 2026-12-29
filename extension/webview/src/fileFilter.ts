import { customField, fold, type Expr, type Term } from 'catsearch';
import { filePattern, globEscape, hasWildcard } from '../../src/config/filePatterns';
import type { WordRow } from '../../src/ui/webviews/wordsProtocol';

const NAME = 'file';

/** A pattern tested against every word is read once. */
const read = new Map<string, ReturnType<typeof filePattern>>();

function pattern(value: string): ReturnType<typeof filePattern> {
  if (!read.has(value)) read.set(value, filePattern(value));
  return read.get(value);
}

/** Whether `file:value` means `path`: by the rules of `include` with a wildcard, as text without one. */
function means(value: string, path: string): boolean {
  if (hasWildcard(value)) return pattern(value)?.(path) ?? false;
  return fold(path).includes(fold(value.replaceAll('\\', '/').replace(/^(\.\/)+/, '')));
}

/** The `file:` field, also written `files:`. `unreadable` says, for a person, that a pattern is not one. */
export const fileField = (unreadable: () => string) =>
  customField<WordRow>({
    name: NAME,
    aliases: ['files'],
    test: (row, value) => row.files.some((path) => means(value, path)),
    empty: (row) => row.files.length === 0,
    // Braces are not among them: the comma in them would end the value.
    unquoted: './\\*?[]!',
    check: (value) => (hasWildcard(value) && !pattern(value) ? unreadable() : null),
  });

/** Every term on the files in `expr`, with whether all of the query depends on it. */
function fileTerms(expr: Expr, required = true): { term: Term; required: boolean }[] {
  switch (expr.kind) {
    case 'term': return expr.field === NAME ? [{ term: expr, required }] : [];
    case 'and': return expr.parts.flatMap((part) => fileTerms(part, required));
    case 'or': return expr.parts.flatMap((part) => fileTerms(part, false));
    case 'not': return fileTerms(expr.inner, false);
  }
}

/** `value` as `include` patterns for the files it means, judged by the `files` there are. */
function patternsFor(value: string, files: readonly string[]): string[] | undefined {
  const meant = new Set(files.filter((path) => means(value, path)));
  if (meant.size === 0) return undefined;
  if (hasWildcard(value)) return [value];
  const part = globEscape(value.replaceAll('\\', '/').replace(/^(\.\/)+/, ''));
  // A folder's name if it is one, else every path it is a part of.
  const ways = [[part], [`**/*${part}*`, `**/*${part}*/**`]];
  return ways.find((way) =>
    files.every((path) => meant.has(path) === way.some((p) => pattern(p)?.(path))));
}

/** Which files the query's words may be in, or `undefined` when it does not say. */
export function filesOf(expr: Expr): ((path: string) => boolean) | undefined {
  const terms = fileTerms(expr).flatMap(({ term, required }) => (required ? [term] : []));
  const isRead = (value: string) => value !== '' && (!hasWildcard(value) || pattern(value) !== undefined);
  const areRead = terms.every((t) => !t.absent && !t.every && t.values.length > 0 && t.values.every(isRead));
  if (terms.length === 0 || !areRead) return undefined;
  return (path) => terms.every((t) => t.values.some((value) => means(value, path)) !== t.negated);
}

/** The patterns that select those of `files` a query asks for, or none when `include` cannot say it. */
export function includeOf(expr: Expr, files: readonly string[]): string[] {
  const [only, ...others] = fileTerms(expr);
  if (!only?.required || others.length > 0) return [];
  const { negated, absent, every, values } = only.term;
  if (negated || absent || every) return [];
  const patterns = values.map((value) => patternsFor(value, files));
  return patterns.includes(undefined) ? [] : [...new Set(patterns.flatMap((p) => p ?? []))];
}
