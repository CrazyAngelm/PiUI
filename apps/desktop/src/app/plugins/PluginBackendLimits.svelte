<script lang="ts">
  import type { PluginPermission } from '../../../../../contracts/piui-plugin-v2';
  import type { PluginBackendLimitsV1 } from '../../../../../contracts/plugins-v1';
  import { t } from '../../features/locale/language';

  /**
   * The limits Node's permission model cannot enforce for one backend, in
   * plain words: a Node.js without the model does not run backends at all,
   * and one that cannot block the network leaves it open. What the backend
   * may do is already listed as its permissions, so nothing else is said here.
   */
  interface Props {
    limits: PluginBackendLimitsV1 | undefined;
    permissions: readonly PluginPermission[];
  }
  let { limits, permissions }: Props = $props();

  const network = $derived(permissions.includes('network'));
</script>

{#if limits && !limits.enforced}
  <p class="warn" role="note">{$t('Node.js {0} cannot limit plugin backends, so Nano Desktop will not start this one. Install Node.js 22.13 or later.', [limits.nodeVersion])}</p>
{:else if limits && !network && !limits.network}
  <p class="warn">{$t('This Node.js cannot block network access: the backend can use the network although it does not ask for it.')}</p>
{/if}

<style>
  .warn {
    margin: 0;
    color: var(--piui-warning-text);
    font-size: var(--piui-text-sm);
  }
</style>
