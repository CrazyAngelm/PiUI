<script lang="ts">
  import { onMount } from 'svelte';
  import type { NanoExecutionIncomingDecisionV1, NanoExecutionIncomingPromptV1, NanoTransferNativeProviderV1 } from '../../../../../contracts/nano-execution-ui-v1';
  import { t } from '../../features/locale/language';
  import { nanoExecution, nanoExecutionError } from '../../host-api/nanoExecutionClient';
  import { Button, Dialog, Input } from '../../lib/ui';
  import BackgroundReceiveOption from '../nano/BackgroundReceiveOption.svelte';

  interface Props {
    onClose: () => void;
    onReceived: (sessionId: string) => void;
    trustProject: (workspaceId: string) => Promise<void>;
  }
  let { onClose, onReceived, trustProject }: Props = $props();
  let prompt = $state.raw<NanoExecutionIncomingPromptV1 | undefined>();
  let busy = $state(true);
  let answering = $state(false);
  let code = $state('');
  let error = $state('');
  let attemptId: string | undefined;
  let alive = false;
  let stopping = false;
  let submittedCode = false;

  onMount(() => {
    alive = true;
    const listener = nanoExecution.onIncoming((incoming) => {
      if (!alive) return;
      attemptId = incoming.attemptId;
      prompt = incoming;
      code = '';
      error = submittedCode && incoming.type === 'pair-code' ? 'Check the pairing code and try again.' : '';
      submittedCode = false;
    });
    void listener.then(async () => {
      if (!alive) return;
      try {
        const sessionId = await nanoExecution.receive();
        if (!alive) return;
        if (sessionId) onReceived(sessionId);
        else onClose();
      } catch (failure) {
        if (alive && !stopping) {
          error = nanoExecutionError(failure) === 'sign-in-required'
            ? 'Sign in for connected work to continue.' : 'Could not receive work on this device.';
        } else if (alive) onClose();
      } finally {
        busy = false;
        prompt = undefined;
        attemptId = undefined;
      }
    }, () => {
      busy = false;
      error = 'Could not receive work on this device.';
    });
    return () => {
      alive = false;
      if (attemptId && !stopping) void nanoExecution.receiveReply(attemptId, { type: 'stop' }).catch(() => {});
      void listener.then((stop) => stop(), () => {});
    };
  });

  async function reply(decision: NanoExecutionIncomingDecisionV1, workspaceId: string | undefined = undefined): Promise<void> {
    if (answering || !attemptId) return;
    const current = prompt;
    const attempt = attemptId;
    answering = true;
    stopping = decision.type === 'stop';
    submittedCode = decision.type === 'pair-code';
    error = '';
    try {
      if (workspaceId) await trustProject(workspaceId);
      await nanoExecution.receiveReply(attempt, decision);
      if (current === prompt) prompt = undefined;
    } catch {
      stopping = false;
      submittedCode = false;
      error = workspaceId ? 'Could not trust the received project.' : 'Could not send your decision.';
    } finally {
      answering = false;
    }
  }

  function confirm(accept: boolean): Promise<void> | undefined {
    if (prompt?.type !== 'admit' && prompt?.type !== 'trust-project') return;
    return reply({ type: 'confirm', promptId: prompt.promptId, accept }, accept && prompt.type === 'trust-project' ? prompt.workspaceId : undefined);
  }

  function enterCode(event: SubmitEvent): void {
    event.preventDefault();
    if (prompt?.type === 'pair-code' && code.trim()) void reply({ type: 'pair-code', code: code.trim() });
  }

  function close(): void {
    if (!busy) onClose();
    else if (!answering && prompt) void reply({ type: 'stop' });
  }

  async function signInProvider(provider: NanoTransferNativeProviderV1): Promise<void> {
    try {
      await nanoExecution.nativeSignIn(provider);
      error = '';
    } catch {
      error = 'Could not open native sign-in for transferred work.';
    }
  }
</script>

<Dialog open title={$t('Receive work')} size="sm" dismissible={!busy} closeLabel={$t('Close')}
  onOpenChange={(open) => { if (!open) close(); }}>
  {#if prompt?.type === 'pair-code'}
    <form onsubmit={enterCode}>
      <label for="nano-receive-code">{$t('Code shown on the sending device')}</label>
      <Input id="nano-receive-code" bind:value={code} autocomplete="off" inputmode="numeric" spellcheck={false} required />
      <Button variant="primary" type="submit" disabled={answering || !code.trim()}>{$t('Submit code')}</Button>
    </form>
  {:else if prompt?.type === 'pair-matched'}
    <p role="status">{$t('Codes match. Confirm on the sending device.')}</p>
  {:else if prompt?.type === 'admit'}
    <p>{$t('Accept work from the paired device?')}</p>
    <code>{prompt.transferId}</code>
  {:else if prompt?.type === 'trust-project'}
    <p>{$t('Trust this received project folder?')}</p>
    <code>{prompt.projectPath}</code>
    {#if prompt.pair}<p>{$t('This is a Fusion pair. The lead and its sidekick stay paused until you resume them here.')}</p>{/if}
    <p>{$t('Agents can then work on files in this folder within the permissions of each chat.')}</p>
    <p><strong>{$t('Trust is not a sandbox.')}</strong> {$t('Native agent processes may access more of your computer unless their permission mode is enforced by the harness.')}</p>
  {:else if busy}
    <p role="status">{$t(prompt?.type === 'listening' ? 'Waiting for work from another device…' : 'Preparing to receive work…')}</p>
  {/if}
  {#if !prompt || prompt.type === 'listening'}
    <p>{$t('Sign in once to receive Codex or Antigravity conversations on this device.')}</p>
    <div>
      <Button variant="ghost" onclick={() => void signInProvider('codex')}>{$t('Sign in to Codex for transfers')}</Button>
      <Button variant="ghost" onclick={() => void signInProvider('antigravity')}>{$t('Sign in to Antigravity for transfers')}</Button>
    </div>
  {/if}
  {#if error}<p class="error" role="alert">{$t(error)}</p>{/if}
  <BackgroundReceiveOption />
  {#snippet footer()}
    {#if prompt?.type === 'admit' || prompt?.type === 'trust-project'}
      <Button onclick={() => void confirm(false)} disabled={answering}>{$t('Decline')}</Button>
      <Button variant="primary" onclick={() => void confirm(true)} disabled={answering}>
        {$t(prompt.type === 'trust-project' ? 'Trust folder' : 'Accept work')}
      </Button>
    {:else if busy && prompt}
      <Button onclick={close} disabled={answering}>{$t('Stop receiving')}</Button>
    {:else if !busy}
      <Button onclick={close}>{$t('Close')}</Button>
    {/if}
  {/snippet}
</Dialog>

<style>
  form { display: grid; gap: var(--piui-space-2); }
  form :global(button) { justify-self: start; }
  code { display: block; overflow-wrap: anywhere; color: var(--piui-text-muted); }
  .error { color: var(--piui-danger); }
</style>
