<script lang="ts">
  import { onMount } from 'svelte';
  import type { NanoExecutionDeviceV1, NanoExecutionPairingPromptV1, NanoMoveWorkOutcomeV1, NanoMoveWorkRequestV1 } from '../../../../../contracts/nano-execution-ui-v1';
  import { t } from '../../features/locale/language';
  import { listChatFiles, type ChatFileV1 } from '../../host-api/chatFilesClient';
  import { NANO_EXECUTION_ERROR_COPY, nanoExecution, nanoExecutionError } from '../../host-api/nanoExecutionClient';
  import { Button, Dialog } from '../../lib/ui';
  import { fusionMembership } from '../fusion/fusionMembership.svelte';
  import { NANO_WORK_STATUS_COPY, nanoWorkRecovery } from '../nano/nanoWorkRecovery.svelte';
  import { nanoAccount } from '../nano/nanoAccount.svelte';
  import ContinueInNanoWebDialog from './ContinueInNanoWebDialog.svelte';
  import { useWorkspace } from './context';

  interface Props {
    sessionId: string;
    onClose: () => void;
    onMoved: () => void;
  }
  let { sessionId, onClose, onMoved }: Props = $props();
  const workspace = useWorkspace();
  const session = $derived(workspace.catalog.sessions.find((item) => item.id === sessionId));
  const turnRunning = $derived(session?.status === 'running');
  const native = $derived(session?.harness === 'claude-code' || session?.harness === 'codex' || session?.harness === 'acp:antigravity');
  /** A Fusion lead moves together with its sidekick; the host decides whether the pair can. */
  const pair = $derived(fusionMembership.isLead(sessionId));
  let cancelledWait = $state(false);
  let devices = $state.raw<NanoExecutionDeviceV1[]>([]);
  let files = $state.raw<ChatFileV1[]>([]);
  let busy = $state<'load' | 'pair' | 'move' | undefined>('load');
  let selection = $state<string | undefined>(undefined);
  let pairPrompt = $state.raw<NanoExecutionPairingPromptV1 | undefined>(undefined);
  let outcome = $state<NanoMoveWorkOutcomeV1 | undefined>(undefined);
  let approvedFiles = $state(false);
  let answering = $state(false);
  let declined = false;
  let lastRequest = $state.raw<NanoMoveWorkRequestV1 | undefined>();
  let alive = false;
  let stopPrompt: (() => void) | undefined;
  let error = $state('');
  /** "Continue in Nano Web" copies the chat to Nano Web; it never moves or stops anything here. */
  let webOpen = $state(false);
  const selected = $derived(devices.find((device) => device.id === selection));
  const localDeviceId = $derived(nanoAccount.status?.device?.id);
  const availableFiles = $derived(files.filter((file) => !file.unavailable));
  const filesMissing = $derived(availableFiles.length < files.length);
  const approved = $derived((!native || !filesMissing) && (files.length === 0 || approvedFiles));

  function failureCopy(failure: unknown, fallback: string): string {
    return NANO_EXECUTION_ERROR_COPY[nanoExecutionError(failure)] ?? fallback;
  }

  async function load(): Promise<void> {
    busy = 'load';
    error = '';
    approvedFiles = false;
    let readSavedState = false;
    try {
      const recovery = await nanoWorkRecovery.load(sessionId);
      readSavedState = true;
      if (!alive) return;
      if (recovery) outcome = recovery.state;
      else if (outcome !== 'still-on-this-device') outcome = undefined;
      if (recovery?.state === 'moved') return;
      if (recovery?.state === 'waiting-for-activation') {
        const previous = lastRequest;
        lastRequest = undefined;
        devices = await nanoExecution.devices();
        const target = devices.find((device) => device.id === recovery.target && device.grant === recovery.grant && device.paired);
        selection = target?.id;
        if (target?.grant && target.online) {
          // On retry the host uses the already sealed checkpoint. A reopened
          // dialog cannot approve or discover any new attachments for it.
          lastRequest = previous?.target === target.id && previous.grant === target.grant ? previous
            : { sessionId, target: target.id, grant: target.grant, attachmentIds: [] };
        }
        return;
      }
      if (!stopPrompt) {
        const stop = await nanoExecution.onPrompt((prompt) => {
          if (alive && busy === 'pair') pairPrompt = prompt;
        });
        if (!alive) { stop(); return; }
        stopPrompt = stop;
      }
      [devices, files] = await Promise.all([nanoExecution.devices(), listChatFiles(sessionId)]);
      if (!devices.some((device) => device.id === selection && device.online)) selection = undefined;
    } catch (failure) {
      devices = [];
      files = [];
      selection = undefined;
      error = readSavedState ? failureCopy(failure, 'Connected devices could not be loaded. Check your sign-in and connection.')
        : 'The saved transfer state could not be read.';
    } finally {
      busy = undefined;
    }
  }

  onMount(() => {
    alive = true;
    void load();
    return () => {
      alive = false;
      if (busy === 'pair' && pairPrompt && !answering) void nanoExecution.decide(pairPrompt.attemptId, false).catch(() => {});
      stopPrompt?.();
    };
  });

  async function pairDevice(device: NanoExecutionDeviceV1): Promise<void> {
    busy = 'pair';
    error = '';
    approvedFiles = false;
    declined = false;
    pairPrompt = undefined;
    try {
      await nanoExecution.pair(device.id);
      await load();
    } catch (failure) {
      if (!declined) error = failureCopy(failure, 'Pairing did not finish. Open pairing on the destination and retry.');
    } finally {
      busy = undefined;
      pairPrompt = undefined;
    }
  }

  async function decide(accept: boolean): Promise<void> {
    if (!pairPrompt || answering) return;
    const current = pairPrompt;
    answering = true;
    declined = !accept;
    try {
      await nanoExecution.decide(current.attemptId, accept);
      if (pairPrompt === current) pairPrompt = undefined;
    } catch {
      declined = false;
      error = 'Pairing did not finish. Open pairing on the destination and retry.';
    } finally {
      answering = false;
    }
  }

  async function move(): Promise<void> {
    if (busy) return;
    const request = outcome === 'waiting-for-activation' ? lastRequest
      : selected?.grant && selected.online && approved
        ? { sessionId, target: selected.id, grant: selected.grant, attachmentIds: availableFiles.map((file) => file.id) }
        : undefined;
    if (!request) return;
    busy = 'move';
    cancelledWait = false;
    error = '';
    lastRequest = request;
    try {
      outcome = await nanoExecution.move(request);
      nanoWorkRecovery.update(sessionId, outcome === 'still-on-this-device' ? null : {
        state: outcome, target: request.target, grant: request.grant,
      });
      if (outcome === 'moved') onMoved();
    } catch (failure) {
      error = failureCopy(failure, 'Could not connect to the selected device.');
    } finally {
      busy = undefined;
    }
  }

  async function cancelWaiting(): Promise<void> {
    if (cancelledWait) return;
    cancelledWait = true;
    try {
      await nanoExecution.cancelCheckpoint(sessionId);
    } catch {
      cancelledWait = false;
    }
  }
</script>

{#if webOpen}
  <ContinueInNanoWebDialog {sessionId} onClose={() => (webOpen = false)} />
{:else}
<Dialog open title={$t('Move work')} size="sm" closeLabel={$t('Close')} dismissible={!busy}
  onOpenChange={(open) => { if (!open && !busy) onClose(); }}>
  {#if busy === 'move'}
    {#if pair}
      <p role="status">{$t('Waiting for the pair to settle. Nothing is interrupted. Keep this device on.')}</p>
      <Button variant="ghost" disabled={cancelledWait} onclick={() => void cancelWaiting()}>{$t('Cancel wait')}</Button>
    {:else if turnRunning}
      <p role="status">{$t('Waiting for the current turn to finish. Keep this device on.')}</p>
      <Button variant="ghost" disabled={cancelledWait} onclick={() => void cancelWaiting()}>{$t('Cancel wait')}</Button>
    {:else}
      <p role="status">{$t('Moving work. Keep this device on until the destination confirms.')}</p>
    {/if}
  {:else if busy === 'pair'}
    {#if pairPrompt?.type === 'code'}
      <p>{$t('Enter this code on the destination.')}</p>
      <output class="code">{pairPrompt.code}</output>
      <Button variant="ghost" disabled={answering} onclick={() => void decide(false)}>{$t('Cancel')}</Button>
    {:else if pairPrompt?.type === 'confirm'}
      <p>{$t('Confirm that the destination reported a matching code.')}</p>
      <code class="fingerprint">{pairPrompt.fingerprint}</code>
      <div class="buttons">
        <Button variant="ghost" disabled={answering} onclick={() => void decide(false)}>{$t('Cancel')}</Button>
        <Button variant="primary" disabled={answering} onclick={() => void decide(true)}>{$t('Confirm device')}</Button>
      </div>
    {:else}
      <p role="status">{$t('Waiting for pairing…')}</p>
    {/if}
  {:else if outcome === 'moved'}
    <p role="status">{$t(NANO_WORK_STATUS_COPY.moved)}</p>
    {#if pair}<p>{$t('The pair stays paused on the destination until you resume it there.')}</p>{/if}
  {:else if outcome === 'waiting-for-activation'}
    <p role="status">{$t(NANO_WORK_STATUS_COPY['waiting-for-activation'])}</p>
    {#if selected}<p>{$t('Destination {0}', [selected.name])}</p>{/if}
    {#if !busy && !error && !lastRequest}<p>{$t('Waiting for the original destination to be available.')}</p>{/if}
  {:else if busy === 'load'}
    <p role="status">{$t('Checking connected devices…')}</p>
  {:else}
    {#if outcome === 'still-on-this-device'}
      <p role="status">{$t('Work stays on this device. You can continue here.')}</p>
    {/if}
    {#if devices.length}
      <fieldset>
        <legend>{$t('Destination')}</legend>
        {#each devices as device (device.id)}
          <label class="device">
            <input type="radio" name="destination" value={device.id} bind:group={selection} disabled={!device.online} onchange={() => (approvedFiles = false)} />
            <span>{device.name}</span>
            <small>{!device.online ? $t('Offline') : device.paired ? $t('Paired') : $t('Needs pairing')}</small>
          </label>
        {/each}
      </fieldset>
      {#if selected?.paired && selected.grant}
        <p>{$t('The current branch, unpushed commits, staged and unstaged changes, non-ignored untracked files, and chat history will move. Destination permissions apply.')}</p>
        {#if native}
          <p>{$t('Close this conversation in any other client before moving it. The destination uses its own native sign-in.')}</p>
        {/if}
        {#if pair}<p>{$t('The lead and its sidekick move together and stay paused until you resume them on the destination.')}</p>{/if}
        {#if files.length}
          <fieldset>
            <legend>{$t('Archived chat files')}</legend>
            <ul>
              {#each files as file (file.id)}
                <li>{file.name}{#if file.unavailable} <small>· {$t('Unavailable on this device')}</small>{/if}</li>
              {/each}
            </ul>
            {#if filesMissing}<p>{$t(native ? 'All archived chat files must be available to move this conversation.' : 'Only available chat files will be sent.')}</p>{/if}
            {#if !native || !filesMissing}
              <label class="approval">
                <input type="checkbox" bind:checked={approvedFiles} />
                <span>{$t(availableFiles.length ? 'Send the available chat files' : 'Move without the unavailable chat files')}</span>
              </label>
            {/if}
          </fieldset>
        {/if}
      {:else if selected && localDeviceId}
        <p>{$t('Open Receive work on the destination. For a headless host, use this pairing option.')}</p>
        <code>--pair {localDeviceId}</code>
      {/if}
    {:else if !error}
      <p>{$t('No connected devices are available.')}</p>
    {/if}
  {/if}
  {#if error}<p class="error" role="alert">{$t(error)}</p>{/if}
  {#snippet footer()}
    {#if !busy}<Button variant="ghost" onclick={onClose}>{$t('Close')}</Button>{/if}
    {#if !native && !busy && outcome !== 'moved' && outcome !== 'waiting-for-activation'}
      <Button variant="ghost" onclick={() => (webOpen = true)}>{$t('Continue in Nano Web')}</Button>
    {/if}
    {#if !busy && outcome === 'waiting-for-activation'}
      <Button variant="primary" onclick={() => void (lastRequest ? move() : load())}>{$t('Check destination')}</Button>
    {:else if !busy && outcome !== 'moved' && selected?.online}
      {#if selected.paired && selected.grant}
        <Button variant="primary" disabled={!approved} onclick={() => void move()}>{$t('Move')}</Button>
      {:else}
        <Button variant="primary" onclick={() => selected && void pairDevice(selected)}>{$t('Pair device')}</Button>
      {/if}
    {:else if !busy && error}
      <Button onclick={() => void load()}>{$t('Retry')}</Button>
    {/if}
  {/snippet}
</Dialog>
{/if}

<style>
  fieldset { display: grid; gap: var(--piui-space-2); margin: 0; padding: var(--piui-space-2); border: 1px solid var(--piui-border); border-radius: var(--piui-radius-sm); }
  label { display: grid; gap: var(--piui-space-2); align-items: center; min-height: 32px; }
  .device { grid-template-columns: auto 1fr auto; }
  .approval { grid-template-columns: auto 1fr; }
  small, .fingerprint { color: var(--piui-text-muted); }
  input { accent-color: var(--piui-accent); }
  input:focus-visible { outline: 2px solid var(--piui-focus); outline-offset: 2px; }
  .fingerprint { display: block; overflow-wrap: anywhere; }
  .code { display: block; font: 700 1.5rem var(--piui-font-mono); letter-spacing: .16em; margin-block: var(--piui-space-3); }
  .buttons { display: flex; gap: var(--piui-space-2); margin-top: var(--piui-space-3); }
  .error { color: var(--piui-danger); }
  ul { margin: 0; padding-inline-start: var(--piui-space-4); overflow-wrap: anywhere; }
  fieldset p { margin: 0; }
</style>
