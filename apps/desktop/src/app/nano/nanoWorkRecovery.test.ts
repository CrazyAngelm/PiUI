import { afterEach, describe, expect, it, vi } from 'vitest';
import type { NanoExecutionRecoveryV1 } from '../../../../../contracts/nano-execution-ui-v1';
import { nanoExecution } from '../../host-api/nanoExecutionClient';
import { nanoWorkRecovery } from './nanoWorkRecovery.svelte';

const waiting: NanoExecutionRecoveryV1 = { state: 'waiting-for-activation', target: 'host', grant: 'grant' };
const moved: NanoExecutionRecoveryV1 = { ...waiting, state: 'moved' };

describe('local Nano transfer recovery', () => {
  afterEach(() => vi.restoreAllMocks());

  it('shares the selected chat and dialog journal read', async () => {
    const recover = vi.spyOn(nanoExecution, 'recovery').mockResolvedValue(waiting);
    const selected = nanoWorkRecovery.load('selected');
    expect(nanoWorkRecovery.load('selected')).toBe(selected);
    await expect(selected).resolves.toEqual(waiting);
    expect(recover).toHaveBeenCalledExactlyOnceWith('selected');
    expect(nanoWorkRecovery.get('selected')).toEqual(waiting);
  });

  it('keeps a newer move confirmation when an earlier journal read finishes late', async () => {
    let finish!: (recovery: NanoExecutionRecoveryV1) => void;
    vi.spyOn(nanoExecution, 'recovery').mockReturnValue(new Promise((resolve) => { finish = resolve; }));
    const read = nanoWorkRecovery.load('confirmed');
    nanoWorkRecovery.update('confirmed', moved);
    finish(waiting);
    await expect(read).resolves.toEqual(moved);
    expect(nanoWorkRecovery.get('confirmed')).toEqual(moved);
  });
});
