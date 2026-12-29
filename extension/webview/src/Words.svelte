<script lang="ts">
  import { Schema, Vocabulary, enumField, flagField, numberField, parse, textField, vocabEntry } from 'catsearch';
  import { SearchBar } from 'catsearch/svelte';
  import { SvelteMap } from 'svelte/reactivity';
  import type { ExtensionToWordsMessage, WordRow, WordsCheck, WordsFiles, WordsLabels, WordsState, WordsToExtensionMessage } from '../../src/ui/webviews/wordsProtocol';
  import FileLine from './FileLine.svelte';
  import WordGroup from './WordGroup.svelte';
  import { fileField, filesOf, includeOf } from './fileFilter';
  import { fill } from './fill';
  import { Ticks } from './ticks';

  // @ts-expect-error -- VS Code puts it on the page.
  const vscode: { postMessage(message: WordsToExtensionMessage): void } = acquireVsCodeApi();

  const schema = new Schema<WordRow>(
    [
      // A word offered as its own completion says nothing the list does not.
      textField({ name: 'word', get: (w) => w.word, complete: false }),
      numberField({ name: 'count', get: (w) => w.count }),
      fileField(() => labels?.badPattern ?? ''),
      enumField({ name: 'lang', get: (w) => w.languages }),
      flagField({ name: 'is', flags: { typo: (w) => w.typo } }),
    ],
    { bare: 'word' },
  );

  let labels: WordsLabels | undefined = $state.raw();
  let words: WordRow[] = $state.raw([]);
  let scope: WordsState['scope'] = $state.raw({ include: [], exclude: [] });
  let checked: ReadonlySet<string> = $state.raw(new Set());
  let files = $state.raw<WordsFiles | null>(null);
  let checking = $state<WordsCheck | null>(null);
  let query = $state('');
  let adding = $state(false);
  let refused: { word: string; reason: string }[] = $state.raw([]);
  /** Kept when a word leaves the list: a re-check takes it out and puts it back. */
  const ticks = new Ticks();
  /** The use of each word a click goes to next. */
  const nextUses = new SvelteMap<string, number>();

  /** The files to complete `file:` with: all the config selects, those with the most words first. */
  function fileEntries() {
    const uses: Record<string, number> = Object.fromEntries((files?.selected ?? []).map((file) => [file, 0]));
    for (const file of words.flatMap((w) => w.files)) uses[file] = (uses[file] ?? 0) + 1;
    return Object.entries(uses).sort(([, a], [, b]) => b - a).map(([file, count]) => vocabEntry(file, count));
  }

  const vocabulary = $derived(schema.vocabulary(words).merged(new Vocabulary({ file: fileEntries() })));
  const parsed = $derived(parse(query, schema));
  const shown = $derived(parsed.filter(words));
  /** The files `include` can select: also those it leaves out now. */
  const includable = $derived(files
    ? [...files.selected, ...files.skipped.filter((f) => f.by === 'include').map((f) => f.path)]
    : [...new Set(words.flatMap((w) => w.files))]);
  const inFilter = $derived(filesOf(parsed.expr));
  /** What the filter's files are as `include` patterns, unless the config says just that. */
  const wanted = $derived.by(() => {
    const patterns = includeOf(parsed.expr, includable);
    return patterns.join('\n') === scope.include.join('\n') ? [] : patterns;
  });
  const real = $derived(shown.filter((w) => !w.typo));
  const typos = $derived(shown.filter((w) => w.typo));

  const ticked = $derived(words.filter((w) => ticks.has(w.key)));
  const hidden = $derived(ticked.length - shown.filter((w) => ticks.has(w.key)).length);

  function add() {
    if (adding || ticked.length === 0) return;
    adding = true;
    refused = [];
    vscode.postMessage({ type: 'addWords', payload: ticked.map((w) => w.word) });
  }

  function checkOnly() {
    if (wanted.length > 0 && !checking) vscode.postMessage({ type: 'checkOnly', payload: [...wanted] });
  }

  function checkFiles(paths: string[]) {
    if (paths.length > 0 && !checking) vscode.postMessage({ type: 'checkFiles', payload: paths });
  }

  /** Each word with the reason it was refused for, the words with the same one together. */
  function refusals(): string {
    return [...new Set(refused.map((r) => r.reason))]
      .map((reason) => {
        const refusedFor = refused.filter((r) => r.reason === reason).map((r) => r.word);
        return refusedFor.join(', ') + (reason && ` (${reason})`);
      })
      .join('; ');
  }

  /** The keys in the order they are listed, across both groups. */
  const listed = $derived([...real, ...typos].map((w) => w.key));

  const isSelectAll = (event: KeyboardEvent) => event.key.toLowerCase() === 'a' && (event.ctrlKey || event.metaKey);

  /**
   * Keep Ctrl+A in the panel. The browser selects at once; VS Code, told of the
   * key by a listener on the window, answers with a select-all of its own, which
   * lands late and selects the letter typed since.
   */
  function keepSelectAll(event: KeyboardEvent) {
    if (isSelectAll(event)) event.stopPropagation();
  }

  /** Ctrl+A in the list ticks all that is shown, and unticks it when it is all ticked. */
  function selectAll(event: KeyboardEvent) {
    if (!isSelectAll(event)) return;
    event.preventDefault();
    ticks.setAll(listed, !listed.every((key) => ticks.has(key)));
  }

  // A word fixed in one place since has fewer uses than when it was last clicked.
  const nextUse = (row: WordRow) => (nextUses.get(row.key) ?? 0) % row.count;

  function goTo(row: WordRow) {
    const use = nextUse(row);
    nextUses.set(row.key, use + 1);
    vscode.postMessage({ type: 'goToUse', payload: { key: row.key, use } });
  }

  function receive({ data }: MessageEvent<ExtensionToWordsMessage>) {
    if (data.type === 'setLabels') labels = data.payload;
    else if (data.type === 'setWords') {
      words = data.payload.words;
      scope = data.payload.scope;
      checked = new Set(data.payload.checked);
    }
    else if (data.type === 'setFiles') files = data.payload;
    else if (data.type === 'setChecking') checking = data.payload;
    else {
      adding = false;
      refused = [...data.payload.refused];
      ticks.setAll(data.payload.added.map((word) => word.toLowerCase()), false);
    }
  }

  $effect(() => vscode.postMessage({ type: 'ready' }));
</script>

<svelte:window onmessage={receive} />

{#if labels}
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <main onkeydown={keepSelectAll}>
    <header>
      <div class="search">
        <SearchBar {schema} {vocabulary} bind:value={query} label={labels.search} placeholder={labels.placeholder} />
        {#if files && inFilter}<FileLine {files} {inFilter} {checked} {checking} {labels} check={checkFiles} />{/if}
      </div>
      <div class="actions">
        <button
          class="check"
          aria-busy={checking === 'workspace'}
          aria-disabled={checking !== null}
          onclick={() => { if (!checking) vscode.postMessage({ type: 'checkWorkspace' }); }}
        >
          <span>{checking === 'workspace' ? labels.checking : labels.checkWorkspace}</span>
        </button>
        <button
          aria-disabled={checking !== null || wanted.length === 0}
          title={wanted.length > 0 ? wanted.join('\n') : labels.checkOnlyHint}
          onclick={checkOnly}
        >
          <span>{labels.checkOnly}</span>
        </button>
        <span class="shown" role="status">{fill(labels.shown, shown.length, words.length)}</span>
      </div>
      {#if scope.include.length > 0 || scope.exclude.length > 0}
        <div class="scope">
          <div>
            {#if scope.include.length > 0}<p title={scope.include.join('\n')}>{fill(labels.onlyChecked, scope.include.join(', '))}</p>{/if}
            {#if scope.exclude.length > 0}<p title={scope.exclude.join('\n')}>{fill(labels.notChecked, scope.exclude.join(', '))}</p>{/if}
          </div>
          <button class="link" onclick={() => vscode.postMessage({ type: 'editConfig' })}><span>{labels.editConfig}</span></button>
        </div>
      {/if}
    </header>

    {#if shown.length === 0}
      <p class="empty">{words.length === 0 ? labels.none : labels.noMatch}</p>
    {:else}
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div class="groups" onkeydown={selectAll}>
        <WordGroup title={labels.real} rows={real} {labels} {ticks} {listed} {nextUse} {goTo} />
        <WordGroup title={labels.typos} hint={labels.typosHint} rows={typos} {labels} {ticks} {listed} {nextUse} {goTo} />
      </div>
    {/if}

    <footer>
      {#if refused.length > 0}<p class="refused" role="alert">{fill(labels.refused, refusals())}</p>{/if}
      <div class="actions">
        <button class="add" aria-busy={adding} aria-disabled={adding || ticked.length === 0} onclick={add}>
          <span>{adding ? labels.adding : fill(labels.add, ticked.length)}</span>
        </button>
        {#if hidden > 0}<span class="shown">{fill(labels.hidden, hidden)}</span>{/if}
      </div>
    </footer>
  </main>
{/if}

<style>
  main {
    display: flex;
    flex-direction: column;
    block-size: 100dvh;
    container-type: inline-size;
  }

  header {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    padding: var(--space-3) var(--space-3) var(--space-2);
    border-block-end: var(--hairline) solid var(--line);

    /* Over the list, for the search bar's dropdown. */
    position: relative;
    z-index: var(--z-bar);
  }

  /* The line under the field is the search bar's, for its messages. It is empty
     without one, and says then what the filter means for the files. */
  .search {
    display: grid;
  }

  .search > :global(*) {
    grid-area: 1 / 1;
    min-inline-size: 0;
  }

  .search:has(:global(.cs-chin > :not([hidden]))) > :global(.file-line) {
    visibility: hidden;
  }

  /* It lies over the line, and lets clicks through where it says nothing. */
  .search :global(.cs-bar) {
    pointer-events: none;
  }

  .search :global(:is(.cs-field, .cs-chin > *)) {
    pointer-events: auto;
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2) var(--space-3);
  }

  .shown {
    color: var(--ink-secondary);
    font-size: var(--text-small);
    font-variant-numeric: tabular-nums;
  }

  .scope {
    display: grid;
    grid-template-columns: minmax(0, max-content) max-content;
    align-items: center;
    column-gap: var(--space-3);
    color: var(--ink-secondary);
    font-size: var(--text-small);
  }

  .scope p {
    margin: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  button {
    display: inline-flex;
    align-items: center;
    min-block-size: var(--row);
    padding-inline: var(--space-3);
    border: var(--hairline) solid var(--button-line);
    border-radius: var(--radius);
    background: var(--button);
    color: var(--button-ink);
    font: inherit;
    font-weight: var(--weight-button);
    cursor: pointer;
  }

  button:hover {
    background: var(--button-hover);
  }

  .link,
  .link:hover {
    padding-inline: 0;
    border-color: transparent;
    background: none;
    color: var(--vscode-textLink-foreground);
    font-weight: inherit;
  }

  .link:hover {
    text-decoration: underline;
  }

  button[aria-disabled='true'] {
    color: var(--ink-secondary);
    background: transparent;
    border-color: var(--line);
    cursor: default;
  }

  button[aria-busy='true'] {
    cursor: progress;
  }

  .add:not([aria-disabled='true']) {
    background: var(--button-main);
    color: var(--button-main-ink);
  }

  .add:not([aria-disabled='true']):hover {
    background: var(--button-main-hover);
  }

  .add span {
    font-variant-numeric: tabular-nums;
  }

  footer {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3) var(--space-3);
    border-block-start: var(--hairline) solid var(--line);
  }

  .refused {
    margin: 0;
    max-block-size: calc(4 * var(--leading));
    overflow-y: auto;
    overflow-wrap: anywhere;
    color: var(--vscode-errorForeground);
  }

  button span {
    text-box: trim-both cap alphabetic;
  }

  .groups {
    flex: 1;
    min-block-size: 0;
    overflow-y: auto;
    padding-block-end: var(--space-4);
  }

  .empty {
    flex: 1;
    margin: 0;
    padding: var(--space-4) var(--space-3);
    color: var(--ink-secondary);
  }
</style>
