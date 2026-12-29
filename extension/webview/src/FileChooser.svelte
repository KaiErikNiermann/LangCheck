<!--
  The files of a `file:` filter, to leave some out before they are checked. By
  default that holds for this one check, and what the config excludes stays
  out. Two boxes change that: one adds what is left out to `exclude`, the other
  sets the config's own `exclude` aside this once.
-->
<script lang="ts">
  import { excludesFor } from '../../src/config/filePatterns';
  import type { FileCheck, WordsFiles, WordsLabels } from '../../src/ui/webviews/wordsProtocol';
  import { folderTree, treeRows, type TreeRow } from '../../src/ui/webviews/fileTree';
  import { fill } from './fill';

  interface Props {
    files: WordsFiles;
    inFilter: (path: string) => boolean;
    labels: WordsLabels;
    check: (files: FileCheck) => void;
    /** Called once it has closed, whichever way. */
    closed: () => void;
  }
  const { files, inFilter, labels, check, closed }: Props = $props();

  /** With the config's exclude set aside, a check of more files than this gets a warning. */
  const MANY_FILES = 100;
  /** Folders start open when no more files than this are listed. */
  const OPEN_UP_TO = 200;

  let dialog: HTMLDialogElement;
  let tree: HTMLElement;
  let search = $state('');
  let useExclude = $state(true);
  let save = $state(false);
  /** What was unticked by hand. */
  let out: ReadonlySet<string> = $state.raw(new Set());
  /** Folders opened or closed by hand. */
  let toggled: ReadonlyMap<string, boolean> = $state.raw(new Map());
  let current = $state('');

  const skipped = $derived(files.skipped.filter((file) => inFilter(file.path)));
  /** The files the config's own `exclude` leaves out, each with its pattern. */
  const excluded = $derived(new Map(skipped.flatMap((file) => (file.pattern ? [[file.path, file.pattern]] : []))));
  const alwaysOut = $derived(skipped.filter((file) => file.by === 'exclude' && !file.pattern).length);
  const selected = $derived(files.selected.filter(inFilter));
  const all = $derived([...selected, ...excluded.keys()]);

  const isLocked = (path: string) => useExclude && excluded.has(path);
  const isIn = (path: string) => !out.has(path) && !isLocked(path);

  const chosen = $derived(all.filter(isIn));
  const leftOut = $derived(selected.filter((path) => out.has(path)));
  const patterns = $derived(excludesFor(
    new Set(leftOut),
    // The folder of a file that `include` leaves out is not left out as a whole.
    [...files.selected, ...files.skipped.flatMap((file) => (file.by === 'exclude' ? [] : [file.path]))],
  ));
  const saves = $derived(save && patterns.length > 0);
  const setAside = $derived(useExclude ? 0 : chosen.filter((path) => excluded.has(path)).length);

  const wanted = $derived(search.trim().toLowerCase());
  const folders = $derived(folderTree(all.filter((path) => path.toLowerCase().includes(wanted)), labels.allFiles));
  const isOpen = (key: string) => toggled.get(key) ?? (key === '' || folders.all.length <= OPEN_UP_TO);
  const rows = $derived(treeRows(folders, isOpen));
  /** The row Tab goes to: the one last used, or the first when that is not listed. */
  const tabStop = $derived(rows.some((row) => row.key === current) ? current : rows[0]?.key);

  function stateOf(row: TreeRow): 'true' | 'false' | 'mixed' {
    const count = row.files.filter(isIn).length;
    if (count === 0) return 'false';
    return count === row.files.length ? 'true' : 'mixed';
  }

  const isDisabled = (row: TreeRow) => row.files.every(isLocked);

  /** Untick the row's files, or tick them all when one that could be is not. */
  function tick(row: TreeRow) {
    const free = row.files.filter((path) => !isLocked(path));
    const next = new Set(out);
    const on = free.some((path) => out.has(path));
    for (const path of free) {
      if (on) next.delete(path);
      else next.add(path);
    }
    out = next;
  }

  function toggle(row: TreeRow) {
    if (row.open !== undefined) toggled = new Map(toggled).set(row.key, !row.open);
  }

  function focusRow(row: TreeRow | undefined) {
    if (!row) return;
    current = row.key;
    tree.querySelector<HTMLElement>(`[data-key="${CSS.escape(row.key)}"]`)?.focus();
  }

  /** The keys of a tree: up and down, right into a folder and left out of it, Space for the tick. */
  function onkeydown(event: KeyboardEvent, row: TreeRow, at: number) {
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    const outer = () => rows.slice(0, at).filter((other) => other.level < row.level).at(-1);
    const keys: Record<string, () => void> = {
      ArrowDown: () => focusRow(rows[at + 1]),
      ArrowUp: () => focusRow(rows[at - 1]),
      Home: () => focusRow(rows[0]),
      End: () => focusRow(rows.at(-1)),
      ArrowRight: () => { if (row.open) focusRow(rows[at + 1]); else toggle(row); },
      ArrowLeft: () => { if (row.open) toggle(row); else focusRow(outer()); },
      ' ': () => tick(row),
      Enter: () => { if (row.open === undefined) tick(row); else toggle(row); },
    };
    const act = keys[event.key];
    if (!act) return;
    event.preventDefault();
    act();
  }

  function start() {
    if (chosen.length === 0) return;
    check({ paths: chosen, exclude: saves ? patterns : [], setExcludeAside: !useExclude });
    dialog.close();
  }

  $effect(() => dialog.showModal());
</script>

<dialog bind:this={dialog} aria-labelledby="choose-title" onclose={closed}>
  <h2 id="choose-title">{labels.chooseTitle}</h2>
  <!-- svelte-ignore a11y_autofocus -->
  <input class="search" type="text" autofocus bind:value={search} aria-label={labels.filterFiles} placeholder={labels.filterFiles} />

  <div class="tree" role="tree" aria-label={labels.chooseTitle} aria-multiselectable="true" bind:this={tree}>
    {#each rows as row, at (row.key)}
      {@const pattern = row.open === undefined ? excluded.get(row.key) : undefined}
      <div
        class="row"
        role="treeitem"
        tabindex={row.key === tabStop ? 0 : -1}
        aria-level={row.level}
        aria-expanded={row.open}
        aria-selected={row.key === tabStop}
        aria-checked={stateOf(row)}
        aria-disabled={isDisabled(row)}
        aria-label={row.name}
        data-key={row.key}
        style:--level={row.level - 1}
        title={pattern ? `${row.key}\nexclude: ${pattern}` : row.key || undefined}
        onclick={() => { current = row.key; tick(row); }}
        onkeydown={(event) => onkeydown(event, row, at)}
        onfocus={() => { current = row.key; }}
      >
        <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
        <span class="twist" class:open={row.open} onclick={(event) => { if (row.open !== undefined) { event.stopPropagation(); toggle(row); } }}>
          {#if row.open !== undefined}
            <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M6 3.5 10.5 8 6 12.5" /></svg>
          {/if}
        </span>
        <input
          type="checkbox"
          tabindex="-1"
          aria-hidden="true"
          checked={stateOf(row) === 'true'}
          indeterminate={stateOf(row) === 'mixed'}
          disabled={isDisabled(row)}
        />
        <span class="name">{row.name}</span>
        <span class="detail">
          {#if pattern}exclude: {pattern}{:else if row.open !== undefined}{row.files.filter(isIn).length} / {row.files.length}{/if}
        </span>
      </div>
    {:else}
      <p class="none">{labels.filesNone}</p>
    {/each}
  </div>

  <!-- Over the boxes, so that a line that comes or goes moves none of them. -->
  <div class="notes" role="status">
    {#if alwaysOut > 0}<p>{fill(labels.alwaysLeftOut, alwaysOut)}</p>{/if}
    {#if saves}<p class="patterns" title={patterns.join('\n')}>{fill(labels.addsToExclude, patterns.join(', '))}</p>{/if}
    {#if saves && setAside > 0}<p class="warning">{fill(labels.staysExcluded, setAside)}</p>{/if}
    {#if setAside > 0 && chosen.length > MANY_FILES}<p class="warning">{fill(labels.manyFiles, chosen.length, setAside)}</p>{/if}
  </div>

  <div class="options">
    <label class:off={excluded.size === 0}>
      <input type="checkbox" bind:checked={useExclude} disabled={excluded.size === 0} />
      <span>{fill(labels.useExclude, excluded.size)}</span>
    </label>
    <label class:off={patterns.length === 0}>
      <input type="checkbox" bind:checked={save} disabled={patterns.length === 0} />
      <span>{labels.saveExclude}</span>
    </label>
  </div>

  <div class="actions">
    <button class="button" onclick={() => dialog.close()}><span>{labels.cancel}</span></button>
    <button class="button main" aria-disabled={chosen.length === 0} onclick={start}>
      <span>{fill(labels.checkFiles, chosen.length)}</span>
    </button>
  </div>
</dialog>

<style>
  dialog[open] {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    inline-size: min(100% - 2 * var(--space-3), var(--dialog-width));
    block-size: min(100% - 2 * var(--space-3), var(--dialog-height));
    max-inline-size: none;
    max-block-size: none;
    padding: var(--space-4);
    border: var(--hairline) solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--ink);
  }

  dialog::backdrop {
    background: var(--backdrop);
  }

  h2 {
    margin: 0;
    font-size: var(--text-title);
    font-weight: var(--weight-label);
  }

  .search {
    min-block-size: var(--control);
    padding-inline: var(--space-2);
    border: var(--hairline) solid var(--field-line);
    border-radius: var(--radius);
    background: var(--field);
    color: var(--cs-ink);
    font: inherit;
  }

  .search::placeholder {
    color: var(--cs-ink-secondary);
  }

  .tree {
    flex: 1;
    min-block-size: calc(3 * var(--row));
    overflow-y: auto;
    border: var(--hairline) solid var(--line);
    border-radius: var(--radius);
  }

  .row {
    display: grid;
    grid-template-columns: var(--icon) var(--box) minmax(0, max-content) minmax(0, 1fr);
    align-items: center;
    column-gap: var(--space-2);
    block-size: var(--row);
    padding-inline: calc(var(--space-2) + var(--level) * var(--space-4)) var(--space-3);
    cursor: pointer;

    /* Thousands of files can be listed: those out of sight are not laid out. */
    content-visibility: auto;
    contain-intrinsic-block-size: var(--row);
  }

  .row:hover {
    background: var(--hover);
  }

  .row[aria-disabled='true'] {
    color: var(--ink-secondary);
    cursor: default;
  }

  .twist {
    display: grid;
    block-size: 100%;
    place-items: center;
  }

  svg {
    inline-size: var(--icon);
    block-size: var(--icon);
    fill: none;
    stroke: currentcolor;
  }

  .open svg {
    rotate: 90deg;
  }

  input[type='checkbox'] {
    flex: none;
    inline-size: var(--box);
    block-size: var(--box);
    margin: 0;
    accent-color: var(--focus);
  }

  .row input {
    pointer-events: none;
  }

  .name,
  .detail,
  .patterns {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .detail {
    color: var(--ink-secondary);
    font-size: var(--text-small);
    font-variant-numeric: tabular-nums;
    text-align: end;
  }

  .none,
  .notes p {
    margin: 0;
  }

  .none {
    padding: var(--space-3);
    color: var(--ink-secondary);
  }

  .notes {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    color: var(--ink-secondary);
    font-size: var(--text-small);
  }

  .notes:not(:has(p)) {
    display: none;
  }

  .notes .warning {
    color: var(--warning-ink);
  }

  .options {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }

  label {
    display: flex;
    gap: var(--space-2);
    cursor: pointer;
  }

  /* In the middle of the first line. */
  label input[type='checkbox'] {
    margin-block: calc((var(--leading) - var(--box)) / 2);
  }

  label.off {
    color: var(--ink-secondary);
    cursor: default;
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: end;
    gap: var(--space-2);
    font-variant-numeric: tabular-nums;
  }
</style>
