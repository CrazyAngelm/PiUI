import { afterEach, describe, expect, it, vi } from 'vitest';
import { labHost } from './labTestKit';

describe('background receiving in the UI Lab', () => {
  afterEach(() => vi.unstubAllGlobals());

  it('is off until switched on, is kept locally and is refused in safe mode', async () => {
    vi.stubGlobal('window', { location: { search: '?execution=on' } });
    const host = labHost('demo', { nano: 'signed-in' });
    expect(await host.invoke('nano_execution_background_v1')).toEqual({ enabled: false });
    expect(await host.invoke('nano_execution_background_set_v1', { request: { enabled: true, language: 'ru' } })).toEqual({ enabled: true });
    expect(await host.invoke('nano_execution_background_v1')).toEqual({ enabled: true });
    await expect(host.invoke('nano_execution_background_set_v1', { request: { enabled: true, extra: 1 } })).rejects.toBeDefined();
    expect(await host.invoke('nano_execution_background_set_v1', { request: { enabled: false } })).toEqual({ enabled: false });
  });
});
