<script lang="ts">
  import type { WordRow, WordsLabels } from '../../src/ui/webviews/wordsProtocol';
  import { fill } from './fill';
  import type { Ticks } from './ticks';

  interface Props {
    title: string;
    hint?: string;
    rows: readonly WordRow[];
    labels: WordsLabels;
    ticks: Ticks;
    /** The keys of every group's rows, in order: a range runs across groups. */
    listed: readonly string[];
    /** The use {@link goTo} goes to, the first being 0. */
    nextUse: (row: WordRow) => number;
    goTo: (row: WordRow) => void;
  }

  const { title, hint, rows, labels, ticks, listed, nextUse, goTo }: Props = $props();

  const tickedHere = $derived(rows.filter((row) => ticks.has(row.key)).length);
  const fileName = (path: string) => path.slice(path.lastIndexOf('/') + 1);

  /** Whether Shift was held for the click a change comes from: the change itself does not say. */
  let withShift = false;

  function toggle(box: HTMLInputElement, key: string) {
    if (withShift) ticks.extendTo(key, listed);
    else ticks.set(key, box.checked);
    // The click has flipped the box, and the range may have left the row as it was.
    box.checked = ticks.has(key);
    box.focus();
  }

  /** Up and down move between the rows, staying on the tick boxes or on the words. With Shift they tick along. */
  function move(event: KeyboardEvent) {
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    const from = event.target;
    if (step === undefined || !(from instanceof HTMLElement)) return;
    // A range runs over the words, so it passes a group's own box by.
    const boxes = event.shiftKey ? '.groups li input' : '.groups input';
    const column = [...document.querySelectorAll<HTMLElement>(from.matches('input') ? boxes : '.groups .word')];
    const to = column[column.indexOf(from) + step];
    if (!to) return;
    event.preventDefault();
    to.focus();
    const [start, end] = [from.dataset.key, to.dataset.key];
    if (event.shiftKey && start !== undefined && end !== undefined) ticks.extendFrom(start, end, listed);
  }
</script>

{#if rows.length > 0}
  <section aria-label={title}>
    <h2 title={hint}>
      <input
        type="checkbox"
        aria-label={fill(labels.tickShown, title)}
        title={fill(labels.tickShown, title)}
        checked={tickedHere === rows.length}
        indeterminate={tickedHere > 0 && tickedHere < rows.length}
        onchange={(event) => ticks.setAll(rows.map((row) => row.key), event.currentTarget.checked)}
        onkeydown={move}
      />
      <span class="count">{rows.length}</span>
      <span class="title">{title}</span>
    </h2>
    <ul>
      {#each rows as row (row.key)}
        <li>
          <input
            type="checkbox"
            aria-label={fill(labels.tick, row.word)}
            title={labels.tickRange}
            data-key={row.key}
            checked={ticks.has(row.key)}
            onmousedown={(event) => { if (event.shiftKey) event.preventDefault(); }}
            onclick={(event) => { withShift = event.shiftKey; }}
            onchange={(event) => toggle(event.currentTarget, row.key)}
            onkeydown={move}
          />
          <span class="count">{row.count}</span>
          <button
            class="word"
            title={`${row.word}\n${fill(labels.goTo, nextUse(row) + 1, row.count)}`}
            onclick={() => goTo(row)}
            onkeydown={move}
          >{row.word}</button>
          <span class="suggestion" title={row.suggestion && fill(labels.suggestion, row.suggestion)}>{row.suggestion}</span>
          <span class="files" title={row.files.join('\n')}>
            <span class="file">{fileName(row.files[0] ?? '')}</span>
            {#if row.files.length > 1}<span class="more">{fill(labels.moreFiles, row.files.length - 1)}</span>{/if}
          </span>
        </li>
      {/each}
    </ul>
  </section>
{/if}

<style>
  h2,
  li {
    display: grid;
    grid-template-columns: var(--box) var(--count-width) minmax(0, 3fr) minmax(0, 2fr) minmax(0, 3fr);
    align-items: center;
    column-gap: var(--space-2);
    min-block-size: var(--row);
    padding-inline: var(--space-3);
  }

  h2 {
    margin: 0;
    padding-block-start: var(--space-3);
    color: var(--ink-secondary);
    font-size: var(--text-label);
    font-weight: var(--weight-label);
    letter-spacing: var(--tracking-label);
    text-transform: uppercase;
  }

  .title {
    grid-column: 3 / -1;
  }

  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }

  li {
    /* Thousands of words are listed at once: those out of sight are not laid out. */
    content-visibility: auto;
    contain-intrinsic-block-size: auto var(--row);
    outline: var(--hairline) solid transparent;
    outline-offset: calc(-1 * var(--hairline));
  }

  li:hover {
    background: var(--hover);
    outline-color: var(--hover-line);
  }

  input {
    inline-size: var(--box);
    block-size: var(--box);
    margin: 0;
    accent-color: var(--focus);
  }

  .count {
    color: var(--ink-secondary);
    font-size: var(--text-small);
    font-variant-numeric: tabular-nums;
    text-align: end;
  }

  .word,
  .suggestion,
  .file {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .word {
    justify-self: start;
    max-inline-size: 100%;
    min-block-size: var(--row);
    padding: 0;
    border: 0;
    background: none;
    color: inherit;
    font: inherit;
    text-align: start;
    cursor: pointer;
  }

  .word:hover {
    color: var(--vscode-textLink-activeForeground);
    text-decoration: underline;
  }

  .suggestion {
    color: var(--ink-secondary);
  }

  .files {
    display: flex;
    gap: var(--space-1);
    min-inline-size: 0;
    color: var(--ink-secondary);
    font-size: var(--text-small);
  }

  .more {
    flex: none;
  }

  /* No room for the files beside the word: they go under it. */
  @container (inline-size < 26rem) {
    h2,
    li {
      grid-template-columns: var(--box) var(--count-width) minmax(0, 3fr) minmax(0, 2fr);
    }

    .files {
      grid-column: 3 / -1;
      margin-block-end: var(--space-1);
    }
  }
</style>
