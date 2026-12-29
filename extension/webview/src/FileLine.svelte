<!--
  What a `file:` filter means for the files: how many it matches, how many of
  them were not checked, so that their words are missing, and a check of those.
-->
<script lang="ts">
  import type { WordsCheck, WordsFiles, WordsLabels } from '../../src/ui/webviews/wordsProtocol';
  import { fill } from './fill';

  interface Props {
    files: WordsFiles;
    inFilter: (path: string) => boolean;
    checked: ReadonlySet<string>;
    checking: WordsCheck | null;
    labels: WordsLabels;
    check: (paths: string[]) => void;
  }
  const { files, inFilter, checked, checking, labels, check }: Props = $props();

  const matching = $derived(files.selected.filter(inFilter));
  const unchecked = $derived(matching.filter((path) => !checked.has(path)));
  const leftOut = $derived(matching.length > 0 ? [] : files.skipped.filter((file) => inFilter(file.path)));

  const text = $derived.by(() => {
    if (matching.length > 0) return fill(labels.filesMatching, matching.length, unchecked.length);
    if (leftOut.length === 0) return labels.filesNone;
    return fill(labels.filesLeftOut, leftOut.length, [...new Set(leftOut.map((file) => file.by))].join(', '));
  });
</script>

<div class="file-line">
  <span class="text" class:warning={matching.length === 0} role="status" title={text}>{text}</span>
  {#if matching.length > 0}
    <button
      aria-busy={checking === 'files'}
      aria-disabled={checking !== null || unchecked.length === 0}
      onclick={() => check(unchecked)}
    >{fill(labels.checkFiles, unchecked.length)}</button>
  {/if}
</div>

<style>
  .file-line {
    display: flex;
    align-self: end;
    align-items: center;
    gap: var(--space-3);
    block-size: var(--row);
    font-size: var(--text-small);
    font-variant-numeric: tabular-nums;
  }

  .text {
    min-inline-size: 0;
    overflow: hidden;
    color: var(--ink-secondary);
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .warning {
    color: var(--cs-notice);
  }

  button {
    flex: none;
    block-size: 100%;
    padding: 0;
    border: none;
    background: none;
    color: var(--vscode-textLink-foreground);
    font: inherit;
    cursor: pointer;
  }

  button:hover {
    text-decoration: underline;
  }

  button[aria-disabled='true'] {
    color: var(--ink-secondary);
    text-decoration: none;
    cursor: default;
  }

  button[aria-busy='true'] {
    cursor: progress;
  }
</style>
