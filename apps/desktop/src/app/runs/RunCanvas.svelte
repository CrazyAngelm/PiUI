<script lang="ts">
  import '@xyflow/svelte/dist/style.css';
  import { tick } from 'svelte';
  import { Background, BackgroundVariant, MarkerType, Panel, SvelteFlow } from '@xyflow/svelte';
  import Minus from '@lucide/svelte/icons/minus';
  import Plus from '@lucide/svelte/icons/plus';
  import Maximize from '@lucide/svelte/icons/maximize';
  import { t } from '../../features/locale/language';
  import type { ConnectionKind } from '../../features/orchestration/agentGraph';
  import type { OrchestrationRunV6 } from '../../host-api/orchestrationClient';
  import { Button, IconButton } from '../../lib/ui';
  import PiuiEdge, { type PiuiFlowEdge } from '../pipelines/canvas/PiuiEdge.svelte';
  import FlowBridge, { type FlowApi } from '../pipelines/canvas/FlowBridge.svelte';
  import { connectionLabel } from '../pipelines/canvas/connectionLabel';
  import RunNodeCard, { type RunFlowNode } from './RunNodeCard.svelte';
  import { buildRunGraph } from './runGraph';
  import { STEP_LABEL, type StepView } from './runPresentation';

  interface Props {
    run: OrchestrationRunV6;
    workspaceId: string;
    views: readonly StepView[];
    selectedId: string;
    activity: (sessionId: string | undefined) => string;
    onSelect: (stepId: string) => void;
  }
  let { run, workspaceId, views, selectedId, activity, onSelect }: Props = $props();

  const nodeTypes = { step: RunNodeCard };
  const edgeTypes = { piui: PiuiEdge };
  const markerColor: Record<ConnectionKind, string> = {
    result: 'var(--piui-text-disabled)',
    route: 'var(--piui-accent)',
    send: 'var(--piui-info)',
    observe: 'var(--piui-text-muted)',
    spawn: 'var(--piui-warning)',
  };

  const activeSteps = $derived(views.filter((view) => view.state === 'running' || view.state === 'awaitingApproval'));
  let focusStep = $state<string | undefined>();
  async function centerStep(id: string): Promise<void> {
    focusStep = undefined;
    await tick();
    focusStep = id;
  }

  let container = $state<HTMLDivElement | null>(null);
  let api = $state.raw<FlowApi | undefined>();
  let nodes = $state.raw<RunFlowNode[]>([]);
  let edges = $state.raw<PiuiFlowEdge[]>([]);
  let colorMode = $state<'dark' | 'light' | 'system'>('system');

  $effect(() => {
    const read = () => {
      const theme = document.documentElement.dataset.theme;
      colorMode = theme === 'dark' || theme === 'light' ? theme : 'system';
    };
    read();
    const observer = new MutationObserver(read);
    observer.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
    return () => observer.disconnect();
  });

  // The frozen definition decides the shape; the task journal decides colour.
  const graph = $derived(buildRunGraph(run, workspaceId));

  // One label per step. The shared chat store changes with every streamed
  // token of any chat; the graph is rebuilt only when a label really changes.
  const activityLabels = $derived(JSON.stringify(views.map((view) => activity(view.sessionId))));

  $effect(() => {
    const labels = JSON.parse(activityLabels) as string[];
    const activityOf = new Map(views.map((view, index) => [view.stepId, labels[index] ?? '']));
    const byStep = new Map(views.map((view) => [view.stepId, view]));
    const statusOf = (stepId: string) => byStep.get(stepId)?.state;
    nodes = graph.nodes.flatMap((node) => {
      const view = byStep.get(node.id);
      if (!view) return [];
      return [
        {
          id: node.id,
          type: 'step' as const,
          ariaLabel: view.name,
          position: { x: node.x, y: node.y },
          data: {
            view,
            profile: node.kind === 'router' ? undefined : node.profile,
            router: node.kind === 'router',
            activity: activityOf.get(node.id) ?? '',
          },
          selected: node.id === selectedId,
          draggable: false,
          connectable: false,
          deletable: false,
        },
      ];
    });
    const nameOf = (stepId: string) => byStep.get(stepId)?.name ?? '';
    edges = graph.edges.map((edge) => {
      const router = edge.kind === 'route' ? graph.nodes.find((node) => node.id === edge.from) : undefined;
      const label = edge.kind === 'route' ? router?.router?.branches.find((branch) => branch.id === edge.branchId)?.label : undefined;
      const flowing = statusOf(edge.to) === 'running' || (statusOf(edge.from) === 'running' && edge.kind !== 'result');
      const taken = statusOf(edge.from) === 'succeeded' && statusOf(edge.to) !== 'skipped' && statusOf(edge.to) !== 'onCall';
      return {
        id: `${edge.from}:${edge.to}:${edge.kind}:${edge.branchId ?? ''}`,
        type: 'piui' as const,
        source: edge.from,
        target: edge.to,
        ariaLabel: connectionLabel($t, edge.kind, nameOf(edge.from), nameOf(edge.to)),
        sourceHandle: 'out',
        targetHandle: 'in',
        data: { kind: edge.kind, label },
        animated: flowing,
        class: taken ? 'run-edge--taken' : statusOf(edge.to) === 'skipped' ? 'run-edge--skipped' : '',
        markerEnd: { type: MarkerType.ArrowClosed, width: 14, height: 14, color: markerColor[edge.kind] },
        selectable: false,
        deletable: false,
      };
    });
  });

</script>

<div class="canvas" bind:this={container}>
  <SvelteFlow
    bind:nodes
    bind:edges
    {nodeTypes}
    {edgeTypes}
    {colorMode}
    fitView
    fitViewOptions={{ padding: 0.2, maxZoom: 1.05 }}
    minZoom={0.2}
    maxZoom={1.8}
    nodesDraggable={false}
    nodesConnectable={false}
    elementsSelectable={true}
    deleteKey={null}
    proOptions={{ hideAttribution: true }}
    class="piui-flow"
    onnodeclick={({ node }) => onSelect(node.id)}
    onpaneclick={() => onSelect('')}
  >
    <FlowBridge {container} firstVisibleStep={focusStep} onready={(next) => (api = next)} />
    {#if activeSteps.length}
      <Panel position="top-left">
        <div class="floating active-steps" role="toolbar" aria-label={$t('Active steps')}>
          {#each activeSteps as view (view.stepId)}
            <Button size="sm" variant="ghost" onclick={() => void centerStep(view.stepId)}>{$t(STEP_LABEL[view.state])} · {view.name}</Button>
          {/each}
        </div>
      </Panel>
    {/if}
    <Background variant={BackgroundVariant.Dots} gap={18} size={1.2} />
    <Panel position="bottom-left">
      <div class="floating" role="toolbar" aria-label={$t('Canvas controls')}>
        <IconButton size="sm" label={$t('Zoom out')} onclick={() => api?.zoomOut()}><Minus /></IconButton>
        <IconButton size="sm" label={$t('Zoom in')} onclick={() => api?.zoomIn()}><Plus /></IconButton>
        <IconButton size="sm" label={$t('Fit to screen')} onclick={() => api?.fitView()}><Maximize /></IconButton>
      </div>
    </Panel>
  </SvelteFlow>
</div>

<style>
  .canvas {
    position: relative;
    width: 100%;
    height: 100%;
  }
  .canvas :global(.piui-flow) {
    --xy-background-color: var(--piui-bg);
    --xy-background-pattern-dots-color-default: color-mix(in srgb, var(--piui-text-muted) 28%, transparent);
    --xy-edge-stroke-default: var(--piui-text-disabled);
    --xy-node-border-radius-default: 12px;
    background: var(--piui-bg);
  }
  .canvas :global(.svelte-flow__node) {
    border: 0;
    background: transparent;
    box-shadow: none;
    padding: 0;
  }
  .canvas :global(.svelte-flow__node:focus-visible) {
    outline: 2px solid var(--piui-focus);
    outline-offset: 3px;
    border-radius: 12px;
  }
  .canvas :global(.run-port) {
    width: 8px;
    height: 8px;
    border: 2px solid var(--piui-surface-1);
    background: var(--piui-text-disabled);
    pointer-events: none;
  }
  .canvas :global(.run-edge--taken .piui-edge--result) {
    stroke: var(--piui-success);
    stroke-width: 2;
  }
  .canvas :global(.run-edge--skipped .piui-edge) {
    opacity: 0.35;
  }
  .canvas :global(.svelte-flow__edge.animated .piui-edge) {
    stroke: var(--piui-accent);
    stroke-dasharray: 6 5;
    animation: run-flow 0.6s linear infinite;
  }
  @keyframes run-flow {
    to {
      stroke-dashoffset: -11;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .canvas :global(.svelte-flow__edge.animated .piui-edge) {
      animation: none;
    }
  }
  .active-steps {
    flex-wrap: wrap;
  }
  .floating {
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 4px;
    border: 1px solid var(--piui-border-subtle);
    border-radius: var(--piui-radius-md);
    background: color-mix(in srgb, var(--piui-bg-raised) 92%, transparent);
    box-shadow: var(--piui-shadow-1);
    backdrop-filter: blur(6px);
  }
</style>
