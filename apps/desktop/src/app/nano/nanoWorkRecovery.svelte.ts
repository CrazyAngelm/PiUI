import { SvelteMap } from 'svelte/reactivity';
import type { NanoExecutionRecoveryV1 } from '../../../../../contracts/nano-execution-ui-v1';
import type { WorkspaceSession } from '../../../../../contracts/workspace-v15';
/** The host client loads with its first use, not with the first paint. */
const loadExecution = () => import('../../host-api/nanoExecutionClient');

export function isNativeWorkHarness(harness: WorkspaceSession['harness'] | undefined): boolean {
  return harness === 'claude-code' || harness === 'codex' || harness === 'acp:antigravity';
}

export const NANO_WORK_STATUS_COPY: Readonly<Record<NanoExecutionRecoveryV1['state'], string>> = {
  'waiting-for-activation': 'Paused here. Destination confirmation is still pending.',
  moved: 'Active on the destination. You can close this device.',
};

const saved = new SvelteMap<string, NanoExecutionRecoveryV1 | null>();
const reads = new Map<string, Promise<NanoExecutionRecoveryV1 | null>>();

/** Only the selected chat or an explicitly opened move dialog reads recovery. */
export const nanoWorkRecovery = {
  get: (id: string) => saved.get(id),
  load(id: string): Promise<NanoExecutionRecoveryV1 | null> {
    const pending = reads.get(id);
    if (pending) return pending;
    const read = loadExecution().then(({ nanoExecution }) => nanoExecution.recovery(id)).then((value) => {
      if (reads.get(id) !== read) return saved.get(id) ?? null;
      saved.set(id, value);
      return value;
    }).finally(() => {
      if (reads.get(id) === read) reads.delete(id);
    });
    reads.set(id, read);
    return read;
  },
  update(id: string, value: NanoExecutionRecoveryV1 | null): void {
    reads.delete(id);
    saved.set(id, value);
  },
};
