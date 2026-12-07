<script lang="ts">
  import { untrack } from 'svelte';
  import { t } from '../../features/locale/language';
  import MarkdownContent from '../../components/MarkdownContent.svelte';
  import { orchestrationHost, type OrchestrationRunV6 } from '../../host-api/orchestrationClient';
  import { performRunAction } from '../../features/orchestration/runActions';
  import { Button, Spinner, toasts } from '../../lib/ui';
  import { hostSupports, remoteMode } from '../nano/remoteMode';
  import { remoteRunSupported } from '../pipelines/remotePolicy';
  import type { StepView } from '../runs/runPresentation';
  import ApprovalCard from '../shell/ApprovalCard.svelte';
  import { useWorkspace } from '../shell/context';
  import { chatPipelines } from './chatPipelines.svelte';

  interface Props {
    run: OrchestrationRunV6;
    view: StepView;
    workspaceId: string;
    safeMode: boolean;
  }
  let { run, view, workspaceId, safeMode }: Props = $props();
  const store = useWorkspace();
  const snapshot = $derived(view.sessionId ? store.snapshots[view.sessionId] : undefined);
  const nativeApprovals = $derived(snapshot?.session.runId === run.id ? snapshot.approvals : []);
  const nativePlan = $derived(snapshot?.blocks.filter((block) => block.kind === 'assistant' && block.status !== 'streaming').at(-1)?.text);
  const canDecide = $derived(hostSupports('orchestration_control_flow_v6') && (!remoteMode || remoteRunSupported(run)));

  let result = $state<{ stepId: string; revision: number; text: string | undefined }>();
  let busy = $state(false);
  const shownResult = $derived(result && result.stepId === view.stepId && result.revision === view.task?.revision ? result : undefined);

  $effect(() => {
    const sessionId = view.sessionId;
    if (sessionId) untrack(() => void store.reconcileSession(sessionId));
  });

  $effect(() => {
    const task = view.task;
    if (view.state !== 'awaitingApproval' || !task) return;
    let cancelled = false;
    void chatPipelines.stepText(view.step, task, false).then((text) => {
      if (!cancelled) result = { stepId: task.stepId, revision: task.revision, text };
    });
    return () => { cancelled = true; };
  });

  async function decide(approved: boolean): Promise<void> {
    const task = view.task;
    if (safeMode || busy || !canDecide || task?.status !== 'awaitingApproval') return;
    if (approved && !shownResult?.text) return;
    busy = true;
    try {
      const outcome = await performRunAction(orchestrationHost, {
        type: 'flow',
        request: {
          workspaceId, runId: run.id, expectedRunRevision: run.revision,
          action: { type: 'decide', stepId: task.stepId, taskRevision: task.revision, approved },
        },
      }, safeMode);
      if (outcome.type === 'unconfirmed' || outcome.actionError) {
        toasts.error($t('Could not update the run'), $t(outcome.type === 'unconfirmed' ? outcome.error.message : outcome.actionError?.message ?? ''));
      }
      await chatPipelines.refreshRun(workspaceId, run.id);
    } finally {
      busy = false;
    }
  }
</script>

{#if (snapshot && nativeApprovals.length) || view.state === 'awaitingApproval'}
  <section class="approval" aria-label={$t('Needs approval')}>
    <strong>{view.name} · {$t('Needs approval')}</strong>
    {#if snapshot && nativeApprovals.length}
      {#if nativePlan}<MarkdownContent source={nativePlan} compact={true} />{/if}
      {#each nativeApprovals as approval (approval.id)}
        <ApprovalCard {approval} session={snapshot.session} />
      {/each}
    {:else if !shownResult}
      <p role="status"><Spinner size={12} /> {$t('Reading the answer…')}</p>
    {:else if shownResult.text}
      <MarkdownContent source={shownResult.text} compact={true} />
      {#if canDecide}
        <div class="actions">
          <Button size="sm" variant="primary" disabled={safeMode || busy} onclick={() => void decide(true)}>{$t('Approve result')}</Button>
          <Button size="sm" variant="danger" disabled={safeMode || busy} onclick={() => void decide(false)}>{$t('Reject')}</Button>
        </div>
      {/if}
    {:else}
      <p>{$t('No result recorded')} · {$t('Open run')}</p>
    {/if}
  </section>
{/if}

<style>
  .approval {
    display: grid;
    gap: var(--piui-space-2);
    min-width: 0;
    padding: var(--piui-space-3);
    border: 1px solid var(--piui-warning-border);
    border-radius: var(--piui-radius-md);
    overflow-wrap: anywhere;
  }
  p { margin: 0; color: var(--piui-text-muted); }
  .actions { display: flex; flex-wrap: wrap; gap: var(--piui-space-2); }
</style>
