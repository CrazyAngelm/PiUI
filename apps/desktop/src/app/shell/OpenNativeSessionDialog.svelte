<script lang="ts">
  import {
    NATIVE_SESSION_PROVIDERS, type NativeSessionChoiceV1, type NativeSessionProvider, type NativeSessionSource, type NativeSessionSourceIssueV1,
  } from '../../../../../contracts/workspace-native-sessions-v1';
  import { Button, Dialog } from '../../lib/ui';
  import { t, language } from '../../features/locale/language';
  import { nativeSessionsHost } from '../../host-api/nativeSessions';
  import { relativeTime } from '../format';

  interface Props {
    projectId: string;
    onClose: () => void;
    onOpen: (sessionId: string) => void;
  }
  let { projectId, onClose, onOpen }: Props = $props();
  let provider = $state<NativeSessionProvider | ''>('');
  let choices = $state<NativeSessionChoiceV1[]>([]);
  let sourceIssues = $state<NativeSessionSourceIssueV1[]>([]);
  let querying = $state(false);
  let opening = $state(false);
  let error = $state('');
  let generation = 0;

  const sourceLabel: Record<NativeSessionSource, string> = {
    cli: 'Terminal',
    desktop: 'Desktop',
    sharedLocal: 'Local Claude Code',
  };

  async function list(): Promise<void> {
    const query = ++generation;
    choices = [];
    sourceIssues = [];
    error = '';
    if (!provider) { querying = false; return; }
    querying = true;
    try {
      const result = await nativeSessionsHost.list({ projectId, provider });
      if (query === generation) {
        choices = result.sessions;
        sourceIssues = result.sourceIssues ?? [];
      }
    } catch (cause) {
      if (query === generation) error = cause instanceof Error ? cause.message : 'The operation could not be completed.';
    } finally {
      if (query === generation) querying = false;
    }
  }

  async function open(candidate: string): Promise<void> {
    if (!provider || opening) return;
    opening = true;
    error = '';
    try {
      const result = await nativeSessionsHost.bind({ projectId, provider, candidate });
      onOpen(result.sessionId);
    } catch (cause) {
      error = cause instanceof Error ? cause.message : 'The operation could not be completed.';
    } finally {
      opening = false;
    }
  }
</script>

<Dialog
  open
  title={$t('Open existing session')}
  description={$t('Continue a saved session from this project or one of its Git worktrees. Close the session in its original app before opening it here.')}
  closeLabel={$t('Close')}
  dismissible={!opening}
  onOpenChange={(visible) => { if (!visible) onClose(); }}
>
  <label>
    <span>{$t('Harness')}</span>
    <select value={provider} onchange={(event) => {
      provider = NATIVE_SESSION_PROVIDERS.find((option) => option === event.currentTarget.value) ?? '';
      void list();
    }} disabled={opening}>
      <option value="">{$t('Choose a harness')}</option>
      <option value="claudeCode">Claude Code</option>
      <option value="codex">Codex</option>
      <option value="antigravity">{$t('Antigravity')}</option>
    </select>
  </label>
  {#if provider === 'claudeCode'}
    <p class="muted">{$t('Includes local terminal and Desktop Code sessions available to your Claude Code installation.')}</p>
  {:else if provider === 'codex'}
    <p class="muted">{$t('Includes local Codex terminal and Desktop sessions.')}</p>
  {:else if provider === 'antigravity'}
    <p class="muted">{$t('Includes local terminal and Desktop sessions exposed by your Antigravity installation.')}</p>
  {/if}

  {#if querying}
    <p role="status">{$t('Looking for saved sessions…')}</p>
  {:else if provider && !error && choices.length === 0}
    <p role="status">{$t(sourceIssues.length ? 'No saved sessions were found in the available sources.' : 'No saved sessions were found for this project.')}</p>
  {/if}
  {#if error}<p role="alert" class="error">{$t(error)}</p>{/if}
  {#each sourceIssues as issue (issue.source)}
    <p role="status" class="muted">{$t(sourceLabel[issue.source])} · {$t(issue.message)}</p>
  {/each}
  {#if choices.length > 0}
    <ul>
      {#each choices as choice (choice.candidate)}
        <li>
          <button type="button" class="choice" onclick={() => void open(choice.candidate)} disabled={opening}>
            <strong>{choice.title || $t('Untitled session')}</strong>
            <span class="muted">
              {$t(sourceLabel[choice.source])}
              {#if choice.worktree} · {$t('in worktree {0}', [choice.worktree])}{/if}
              {#if choice.updatedAt} · {relativeTime(choice.updatedAt, $language)}{/if}
            </span>
          </button>
        </li>
      {/each}
    </ul>
  {/if}
  {#snippet footer()}
    {#if provider}
      <Button variant="ghost" onclick={() => void list()} disabled={querying || opening}>{$t('Refresh')}</Button>
    {/if}
    <Button variant="ghost" onclick={onClose} disabled={opening}>{$t('Close')}</Button>
  {/snippet}
</Dialog>

<style>
  label { display: flex; flex-direction: column; gap: var(--piui-space-2); }
  select, .choice {
    width: 100%;
    border: 1px solid var(--piui-border);
    border-radius: var(--piui-radius-md);
    padding: var(--piui-space-2);
    background: var(--piui-bg-raised);
    color: var(--piui-text);
    font: inherit;
  }
  ul { display: grid; gap: var(--piui-space-2); margin: 0; padding: 0; list-style: none; }
  .choice { display: grid; gap: var(--piui-space-1); text-align: start; overflow-wrap: anywhere; }
  .choice:hover { background: var(--piui-hover); }
  .muted { color: var(--piui-text-muted); font-size: var(--piui-text-sm); }
  .error { color: var(--piui-danger); }
</style>
