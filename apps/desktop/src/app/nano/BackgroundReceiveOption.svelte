<script lang="ts">
  import { onMount } from 'svelte';
  import { get } from 'svelte/store';
  import { language, t } from '../../features/locale/language';
  import { NANO_EXECUTION_ERROR_COPY, nanoExecution, nanoExecutionError } from '../../host-api/nanoExecutionClient';

  let enabled = $state(false);
  let busy = $state(true);
  let error = $state('');
  let alive = false;

  onMount(() => {
    alive = true;
    void nanoExecution.background().then(
      (state) => { if (alive) enabled = state.enabled; },
      () => { if (alive) error = 'Could not change background receiving.'; },
    ).finally(() => { if (alive) busy = false; });
    return () => { alive = false; };
  });

  async function change(next: boolean): Promise<void> {
    if (busy) return;
    busy = true;
    error = '';
    try {
      enabled = (await nanoExecution.setBackground(next, get(language))).enabled;
    } catch (failure) {
      error = NANO_EXECUTION_ERROR_COPY[nanoExecutionError(failure)] ?? 'Could not change background receiving.';
    } finally {
      if (alive) busy = false;
    }
  }
</script>

<fieldset>
  <legend>{$t('Background receiving')}</legend>
  <label>
    <input type="checkbox" checked={enabled} disabled={busy} onchange={(event) => void change(event.currentTarget.checked)} />
    <span>{$t('Receive work from paired devices in the background')}</span>
  </label>
  <p>{$t('While this is on, you are signed in and safe mode is off, this app listens for work from paired devices. The first work from a device, and any other work from it, is put to you in a system question that names the device; nothing is written before you answer Yes. Turning this off forgets those choices.')}</p>
  {#if error}<p class="error" role="alert">{$t(error)}</p>{/if}
</fieldset>

<style>
  fieldset { display: grid; gap: var(--piui-space-2); margin: var(--piui-space-3) 0 0; padding: var(--piui-space-2); border: 1px solid var(--piui-border); border-radius: var(--piui-radius-sm); }
  label { display: grid; grid-template-columns: auto 1fr; gap: var(--piui-space-2); align-items: center; min-height: 32px; }
  input { accent-color: var(--piui-accent); }
  input:focus-visible { outline: 2px solid var(--piui-focus); outline-offset: 2px; }
  p { margin: 0; color: var(--piui-text-muted); }
  .error { color: var(--piui-danger); }
</style>
