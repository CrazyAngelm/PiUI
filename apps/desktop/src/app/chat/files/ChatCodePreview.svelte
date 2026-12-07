<script lang="ts">
  import { onDestroy } from 'svelte';
  import { t } from '../../../features/locale/language';
  import { chatFileText, resolveChatFile, type ChatFileV1 } from '../../../host-api/chatFilesClient';
  import { Button } from '../../../lib/ui';

  interface Props {
    sessionId: string;
    files: readonly ChatFileV1[];
  }
  let { sessionId, files }: Props = $props();
  const textFiles = $derived([...new Map(files
    .filter((file) => file.kind === 'text' && file.previewable)
    .map((file) => [file.id, file])).values()]);
  let path = $state('');
  let shown = $state<{ name: string; text: string }>();
  let error = $state('');
  let busy = $state(false);
  let closed = false;
  onDestroy(() => { closed = true; });

  async function show(file: ChatFileV1 | undefined = undefined): Promise<void> {
    if (busy) return;
    const relativePath = path.trim();
    if (!file && !relativePath) return;
    busy = true;
    error = '';
    shown = undefined;
    try {
      const source = file ?? await resolveChatFile(sessionId, relativePath);
      if (closed) return;
      if (source?.kind !== 'text' || !source.previewable) {
        error = 'This file cannot be previewed as source text.';
        return;
      }
      const text = await chatFileText(sessionId, source.id);
      if (!closed) shown = { name: source.name, text };
    } catch {
      if (!closed) error = 'This file cannot be previewed as source text.';
    } finally {
      if (!closed) busy = false;
    }
  }
</script>

<section class="source" aria-label={$t('Code')}>
  <h3>{$t('Code')}</h3>
  <form onsubmit={(event) => { event.preventDefault(); void show(); }}>
    <label>
      {$t('Project-relative file path')}
      <input bind:value={path} autocomplete="off" spellcheck="false" />
    </label>
    <Button type="submit" size="sm" disabled={!path.trim() || busy} loading={busy}>{$t('Preview source')}</Button>
  </form>
  {#if textFiles.length}
    <ul>
      {#each textFiles as file (file.id)}
        <li><Button size="sm" variant="ghost" disabled={busy} onclick={() => void show(file)}>{file.name}</Button></li>
      {/each}
    </ul>
  {/if}
  {#if error}<p role="alert">{$t(error)}</p>{/if}
  {#if shown}
    <h4>{shown.name}</h4>
    <pre><code>{shown.text}</code></pre>
  {/if}
</section>

<style>
  .source, form, label { display: grid; min-width: 0; gap: var(--piui-space-2); }
  h3, h4, p, pre, ul { margin: 0; overflow-wrap: anywhere; }
  h3, h4 { font-size: var(--piui-text-sm); }
  label { color: var(--piui-text-muted); font-size: var(--piui-text-sm); }
  input {
    min-width: 0;
    padding: var(--piui-space-2);
    border: 1px solid var(--piui-border);
    border-radius: var(--piui-radius-sm);
    background: var(--piui-surface-1);
    color: var(--piui-text);
  }
  ul { padding: 0; list-style: none; }
  pre {
    padding: var(--piui-space-2);
    border-radius: var(--piui-radius-sm);
    background: var(--piui-code-surface);
    white-space: pre-wrap;
  }
</style>
