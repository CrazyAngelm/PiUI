import { describe, expect, it } from 'vitest';
import { NANO_EXECUTION_ERROR_COPY, nanoExecutionError } from './nanoExecutionClient';

describe('connected work failures', () => {
  it('keeps the unsupported Git state as its own failure with its own instruction', () => {
    expect(nanoExecutionError('git-state')).toBe('git-state');
    expect(NANO_EXECUTION_ERROR_COPY['git-state']).toMatch(/Git operation or file path/);
    // Anything the host did not name is still an unavailable device.
    expect(nanoExecutionError('WORK_TRANSFER_GIT_STATE')).toBe('unavailable');
    expect(NANO_EXECUTION_ERROR_COPY.unavailable).toBeUndefined();
  });

  it('names the two Fusion failures and gives each an instruction', () => {
    for (const code of ['unsupported-pair', 'peer-without-fusion'] as const) {
      expect(nanoExecutionError(code)).toBe(code);
      expect(NANO_EXECUTION_ERROR_COPY[code]).toMatch(/Fusion pair/);
    }
    expect(NANO_EXECUTION_ERROR_COPY['peer-without-fusion']).toMatch(/Nothing was stopped here/);
  });
});
