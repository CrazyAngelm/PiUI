<script lang="ts">
  import { onMount } from 'svelte';
  import type { NanoWebSendV1 } from '../../../../../contracts/nano-web-send-v1';
  import { t } from '../../features/locale/language';
  import { listChatFiles, type ChatFileV1 } from '../../host-api/chatFilesClient';
  import { NANO_WEB_SEND_ERROR_COPY, NanoWebSendOperationError, nanoWebSend } from '../../host-api/nanoWebSendClient';
  import { Button, Dialog } from '../../lib/ui';
  import { nanoAccount } from '../nano/nanoAccount.svelte';

  interface Props {
    sessionId: string;
    onClose: () => void;
  }
  let { sessionId, onClose }: Props = $props();

  let files = $state.raw<ChatFileV1[]>([]);
  let loading = $state(true);
  let sending = $state(false);
  /** Chosen by the person. Preselected only when the account has exactly one workspace, visibly. */
  let workspaceId = $state<string | undefined>(undefined);
  let approved = $state.raw<ReadonlySet<string>>(new Set());
  let consent = $state(false);
  let error = $state('');
  let notice = $state('');
  let result = $state.raw<NanoWebSendV1 | undefined>(undefined);
  let alive = false;

  const signedIn = $derived(nanoAccount.status?.state === 'signed-in');
  const workspaces = $derived(signedIn ? (nanoAccount.status?.workspaces ?? []) : []);
  const target = $derived(workspaces.find((workspace) => workspace.id === workspaceId));
  const available = $derived(files.filter((file) => !file.unavailable));
  const chosen = $derived(available.filter((file) => approved.has(file.id)));
  const ready = $derived(signedIn && target !== undefined && consent && !sending && !loading);

  $effect(() => {
    if (workspaceId === undefined && workspaces.length === 1) workspaceId = workspaces[0]?.id;
    else if (workspaceId !== undefined && target === undefined) workspaceId = undefined;
  });

  onMount(() => {
    alive = true;
    void (async () => {
      try {
        const listed = await listChatFiles(sessionId);
        if (alive) files = listed;
      } catch {
        // The chat itself can still be sent without files.
        if (alive) notice = 'The chat files could not be listed. The chat can still be sent without files.';
      } finally {
        if (alive) loading = false;
      }
    })();
    return () => { alive = false; };
  });

  /** The consent names this workspace and these files: a change asks for it again. */
  function changed(): void {
    consent = false;
    error = '';
  }

  function toggle(file: ChatFileV1, on: boolean): void {
    const next = new Set(approved);
    if (on) next.add(file.id);
    else next.delete(file.id);
    approved = next;
    changed();
  }

  async function send(): Promise<void> {
    if (!ready || target === undefined) return;
    sending = true;
    error = '';
    try {
      result = await nanoWebSend.send({
        sessionId,
        workspaceId: target.id,
        attachmentIds: chosen.map((file) => file.id),
        consent: true,
      });
    } catch (failure) {
      const code = failure instanceof NanoWebSendOperationError ? failure.code : 'unavailable';
      error = NANO_WEB_SEND_ERROR_COPY[code];
    } finally {
      sending = false;
    }
  }
</script>

<Dialog open title={$t('Continue in Nano Web')} size="sm" closeLabel={$t('Close')} dismissible={!sending}
  onOpenChange={(open) => { if (!open && !sending) onClose(); }}>
  {#if result}
    <p role="status">
      {$t(result.replayed ? 'This exact chat was already sent to {0}. No second dialog was created.' : 'Sent to {0}: {1} messages, {2} files. Open Nano Web to continue with Hermes.',
        result.replayed ? [result.workspaceName] : [result.workspaceName, String(result.imported), String(result.attachments)])}
    </p>
  {:else if sending}
    <p role="status">{$t('Sending this chat to Nano Web…')}</p>
  {:else if !signedIn}
    <p>{$t('Sign in to Nano to continue this chat in Nano Web.')}</p>
  {:else}
    <p>{$t('Hermes will open a new dialog in Nano Web with this chat as context. This chat stays here unchanged. No agent runs here, and no Git state or project files are sent.')}</p>
    {#if workspaces.length}
      <fieldset>
        <legend>{$t('Nano workspace')}</legend>
        {#each workspaces as workspace (workspace.id)}
          <label class="choice">
            <input type="radio" name="workspace" value={workspace.id} bind:group={workspaceId} onchange={changed} />
            <span>{workspace.name}</span>
          </label>
        {/each}
      </fieldset>
    {:else}
      <p>{$t('No Nano workspace is available.')}</p>
    {/if}
    <fieldset>
      <legend>{$t('Chat files to send')}</legend>
      {#if loading}
        <p role="status">{$t('Checking chat files…')}</p>
      {:else if files.length}
        <p class="hint">{$t('No file is sent unless you select it.')}</p>
        {#each files as file (file.id)}
          <label class="choice">
            <input type="checkbox" checked={approved.has(file.id)} disabled={file.unavailable === true}
              onchange={(event) => toggle(file, event.currentTarget.checked)} />
            <span>{file.name}{#if file.unavailable} <small>· {$t('Unavailable on this device')}</small>{/if}</span>
          </label>
        {/each}
      {:else}
        <p class="hint">{$t('This chat has no files.')}</p>
      {/if}
    </fieldset>
    <label class="choice consent">
      <input type="checkbox" bind:checked={consent} disabled={target === undefined} />
      <span>
        {#if target}
          {$t(chosen.length ? 'I agree to send this chat and {0} selected files to the workspace “{1}” in Nano Web.' : 'I agree to send this chat to the workspace “{0}” in Nano Web.',
            chosen.length ? [String(chosen.length), target.name] : [target.name])}
        {:else}
          {$t('Choose a workspace first.')}
        {/if}
      </span>
    </label>
    {#if notice}<p class="hint">{$t(notice)}</p>{/if}
  {/if}
  {#if error}<p class="error" role="alert">{$t(error)}</p>{/if}
  {#snippet footer()}
    {#if !sending}<Button variant="ghost" onclick={onClose}>{$t('Close')}</Button>{/if}
    {#if !sending && !result && signedIn}
      <Button variant="primary" disabled={!ready} onclick={() => void send()}>{$t('Send to Nano Web')}</Button>
    {/if}
  {/snippet}
</Dialog>

<style>
  fieldset { display: grid; gap: var(--piui-space-2); margin: 0; padding: var(--piui-space-2); border: 1px solid var(--piui-border); border-radius: var(--piui-radius-sm); }
  p { margin: 0; }
  .choice { display: grid; grid-template-columns: auto 1fr; gap: var(--piui-space-2); align-items: center; min-height: 32px; overflow-wrap: anywhere; }
  .consent { margin-top: var(--piui-space-3); }
  .hint, small { color: var(--piui-text-muted); }
  .error { color: var(--piui-danger); }
  input { accent-color: var(--piui-accent); }
  input:focus-visible { outline: 2px solid var(--piui-focus); outline-offset: 2px; }
</style>
