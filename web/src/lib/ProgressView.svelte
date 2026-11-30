<script lang="ts">
  // One long operation's progress: the step it's on and, when known, a bar.
  import type { ProgressEvent } from "../engine-client/protocol";
  import { t, type I18nKey } from "./i18n";

  let { event, title = "" }: { event: ProgressEvent | null; title?: string } = $props();

  const stageText = $derived(event ? t(`stage.${event.stage}` as I18nKey) : "");
  const fraction = $derived.by(() => {
    if (!event) return null;
    if (typeof event.percent === "number") return event.percent / 100;
    if (event.total && event.done !== undefined) return event.done / event.total;
    return null;
  });

  function size(n: number): string {
    if (n >= 1e9) return `${(n / 1e9).toFixed(2)} GB`;
    if (n >= 1e6) return `${(n / 1e6).toFixed(1)} MB`;
    if (n >= 1e3) return `${Math.round(n / 1e3)} KB`;
    return `${n} B`;
  }
</script>

<div class="progress" aria-live="polite">
  {#if title}<p class="title">{title}</p>{/if}
  <p class="stage">
    {stageText}
    {#if event?.done !== undefined && event.total}
      <span class="muted">{size(event.done)} / {size(event.total)}</span>
    {:else if event?.done !== undefined}
      <span class="muted">{size(event.done)}</span>
    {/if}
  </p>
  <div class="bar" class:indeterminate={fraction === null} role="progressbar"
       aria-valuemin="0" aria-valuemax="100" aria-valuenow={fraction === null ? undefined : Math.round(fraction * 100)}>
    <div class="fill" style:width={fraction === null ? "30%" : `${Math.min(100, fraction * 100)}%`}></div>
  </div>
</div>

<style>
  .progress {
    display: grid;
    gap: 6px;
  }

  p {
    margin: 0;
  }

  .title {
    font-weight: 600;
  }

  .stage {
    display: flex;
    justify-content: space-between;
    gap: 8px;
    font-size: 0.92rem;
  }

  .bar {
    height: 8px;
    border-radius: 4px;
    background: var(--separator);
    overflow: hidden;
  }

  .fill {
    height: 100%;
    border-radius: 4px;
    background: var(--accent);
    transition: width 0.2s ease;
  }

  .indeterminate .fill {
    animation: slide 1.2s ease-in-out infinite;
  }

  @keyframes slide {
    from {
      transform: translateX(-100%);
    }
    to {
      transform: translateX(340%);
    }
  }
</style>
