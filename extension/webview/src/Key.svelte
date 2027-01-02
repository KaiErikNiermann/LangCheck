<!--
  A key, as it is drawn on a keyboard.

  The arrows are drawn here rather than typed as characters: the font of the
  editor may have none, and the one they then come from draws them at its own
  size and height, off the middle of the key.
-->
<script lang="ts">
  const ARROWS: Record<string, { name: string; path: string }> = {
    ArrowUp: { name: 'Up arrow', path: 'M6 10V2M2.5 5.5 6 2l3.5 3.5' },
    ArrowDown: { name: 'Down arrow', path: 'M6 2v8M2.5 6.5 6 10l3.5-3.5' },
    ArrowLeft: { name: 'Left arrow', path: 'M10 6H2M5.5 2.5 2 6l3.5 3.5' },
    ArrowRight: { name: 'Right arrow', path: 'M2 6h8M6.5 2.5 10 6l-3.5 3.5' },
  };

  /** What is written on the key, or the `KeyboardEvent.key` of an arrow. */
  let { key }: { key: string } = $props();
  const arrow = $derived(ARROWS[key]);
</script>

<kbd>{#if arrow}<svg viewBox="0 0 12 12" role="img" aria-label={arrow.name}><path d={arrow.path} /></svg>{:else}<span>{key}</span>{/if}</kbd>

<style>
  kbd {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    box-sizing: border-box;
    block-size: 18px;
    min-inline-size: 18px;
    padding-inline: 5px;
    vertical-align: middle;
    background: var(--vscode-keybindingLabel-background, rgba(128,128,128,0.15));
    border: 1px solid var(--vscode-keybindingLabel-border, rgba(128,128,128,0.25));
    border-radius: 3px;
    font-size: 11px;
    font-family: var(--vscode-font-family);
    white-space: nowrap;
  }

  /* The letters in the middle, not the line they stand on. */
  span {
    display: block;
    text-box: trim-both cap alphabetic;
  }

  svg {
    flex: none;
    inline-size: 12px;
    block-size: 12px;
    fill: none;
    stroke: currentcolor;
    stroke-width: 1.25;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
</style>
