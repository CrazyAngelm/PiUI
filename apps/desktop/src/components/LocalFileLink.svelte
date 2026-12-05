<script lang="ts">
  import { onDestroy, type Snippet } from 'svelte';
  import { useTranslation } from '../features/locale/context';
  import { toasts } from '../lib/ui';
  import type { ConversationChatFiles } from '../shared/conversation/context';

  /** Text links resolve on activation. An image resolves once so it can be shown (ADR-074). */
  let {
    href,
    mention,
    files,
    image,
    alt,
    copy,
    children,
  }: {
    href: string;
    mention: string;
    files: ConversationChatFiles;
    image: boolean;
    alt: string;
    copy: (value: string, done: string) => Promise<void>;
    children: Snippet;
  } = $props();
  const t = useTranslation();

  let found = $state.raw<Awaited<ReturnType<ConversationChatFiles['find']>>>(null);
  let picture = $state.raw<Awaited<ReturnType<ConversationChatFiles['image']>>>(null);
  let pendingImageFile: ReturnType<ConversationChatFiles['find']> | undefined;
  let mounted = true;
  let activating = false;
  onDestroy(() => { mounted = false; });

  $effect(() => {
    if (!image) return;
    const name = mention;
    const controller = new AbortController();
    const { signal } = controller;
    found = null;
    const lookup = files.find(name);
    pendingImageFile = lookup;
    void (async () => {
      try {
        const file = await lookup;
        if (signal.aborted || !files.enabled() || file === null) return;
        found = file;
        const shown = await files.image(file, signal);
        if (signal.aborted || !files.enabled()) shown?.release();
        else picture = shown;
      } catch {
        // The file can still be saved if its bytes cannot be shown.
      } finally {
        if (pendingImageFile === lookup) pendingImageFile = undefined;
      }
    })();
    return () => {
      controller.abort();
      clearPicture();
    };
  });

  function clearPicture(): void {
    picture?.release();
    picture = null;
  }

  async function activate(): Promise<void> {
    if (!mounted || activating) return;
    if (!files.enabled()) {
      await copy(href, $t('Copied'));
      return;
    }
    activating = true;
    const name = mention;
    const destination = href;
    const current = (): boolean => mounted && mention === name && href === destination && files.enabled();
    try {
      let file = found;
      try {
        file ??= await (pendingImageFile ?? files.find(name));
      } catch {
        file = null;
      }
      if (!current()) return;
      if (file === null) await copy(destination, $t('This file is not in the chat. Its path was copied instead.'));
      else await files.save(file.id);
    } catch {
      if (current()) toasts.error($t('The file action could not be completed.'));
    } finally {
      activating = false;
    }
  }

  function onKey(event: KeyboardEvent): void {
    if (event.key === 'Enter' || event.key === ' ') {
      event.preventDefault();
      void activate();
    }
  }
</script>

{#if found === null}
  <span class="local-link" role="button" tabindex="0" title={href} aria-label={$t('Save or copy {0}', [href])} onclick={() => void activate()} onkeydown={onKey}>{@render children()}</span>
{:else if picture !== null}
  <span class="picture" role="button" tabindex="0" title={found.name} aria-label={$t('Save {0}', [found.name])} onclick={() => void activate()} onkeydown={onKey}><img src={picture.src} {alt} onerror={clearPicture} /></span>
{:else}
  <span class="file-link" role="button" tabindex="0" title={found.name} aria-label={$t('Save {0}', [found.name])} onclick={() => void activate()} onkeydown={onKey}>{@render children()}</span>
{/if}

<style>
  .local-link { padding: .08em .3em; border-radius: 5px; background: color-mix(in srgb, var(--piui-surface-1) 70%, transparent); color: var(--piui-text); font-family: var(--piui-font-mono); font-size: .86em; white-space: break-spaces; cursor: copy; }
  .local-link:hover { background: var(--piui-surface-2); }
  .file-link { color: var(--piui-accent); text-decoration: underline; text-decoration-style: dashed; text-decoration-color: color-mix(in srgb, var(--piui-accent) 55%, transparent); text-underline-offset: .18em; cursor: pointer; border-radius: 3px; }
  .file-link:hover { text-decoration-color: currentColor; }
  .picture { display: block; width: fit-content; max-width: 100%; margin: .4em 0; cursor: pointer; border-radius: var(--piui-radius-md); overflow: hidden; }
  .picture img { display: block; max-width: 100%; max-height: 480px; height: auto; }
  .local-link:focus-visible, .file-link:focus-visible, .picture:focus-visible { outline: 2px solid var(--piui-focus); outline-offset: 1px; }
</style>
