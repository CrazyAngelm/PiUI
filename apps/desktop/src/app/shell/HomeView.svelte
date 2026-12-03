<script lang="ts">
  import { t } from '../../features/locale/language';
  import type { WorkspaceSummary } from '../../../../../contracts/workspace-v15';
  import NewChatComposer from './NewChatComposer.svelte';
  import { newChatPlacement } from '../worktrees/newChatPlacement.svelte';
  import { useWorkspace } from './context';
  import RemoteAccessDetails from '../nano/RemoteAccessDetails.svelte';
  import { remoteMode, remoteChatOnly } from '../nano/remoteMode';

  import { remotePhone } from '../nano/remotePhone.svelte';
  import { harnessMeta } from '../harnessMeta';
  import Asterisk from '@lucide/svelte/icons/asterisk';

  let composer = $state<NewChatComposer>();
  const phoneHarness = $derived(composer?.currentHarness());

  interface Props {
    onTrust: (workspace: WorkspaceSummary) => void;
  }
  let { onTrust }: Props = $props();
  const store = useWorkspace();
  let accessOpen = $state(false);
  const loadHandoffBanner = () => import('../handoff/HandoffBanner.svelte');

  const noHarness = $derived(!store.catalogLoading && !store.catalog.harnesses.some((item) => item.status === 'available'));
</script>

<section class="home" class:home--remote={remoteMode} class:home--phone={remotePhone.current} aria-labelledby="home-title">
  <div class="home__inner">
    <div class="hero">
      {#if remotePhone.current}
        <span class="device-link" aria-hidden="true"></span>
        <h1 id="home-title">{$t('New chat')}<span class="cursor" aria-hidden="true"></span></h1>
        {#if phoneHarness}
          <button type="button" class="hero__agent" aria-label={$t('Who answers') + ': ' + harnessMeta(phoneHarness).label} onclick={() => composer?.openAgentSettings()}>
            <Asterisk size={16} />{harnessMeta(phoneHarness).label}
          </button>
        {/if}
      {:else}
        <h1 id="home-title">{$t('What should we work on?')}</h1>
      {/if}
      {#if remoteChatOnly()}
        <p class="hero__hint">{$t('This computer shares chats. Update Nano Desktop on it to open pipelines and runs here.')}</p>
      {/if}
      {#if remoteMode && !remotePhone.current}
        <button type="button" class="link" onclick={() => (accessOpen = true)}>{$t('Remote access details')}</button>
        <RemoteAccessDetails bind:open={accessOpen} />
      {/if}
      {#if noHarness}
        <p class="hero__hint">
          {$t('No agent harness is ready yet.')}
          {#if !remoteMode}
            <button type="button" class="link" onclick={() => store.navigate({ name: 'settings', section: 'harnesses' })}>{$t('Set up harnesses')}</button>
          {/if}
        </p>
      {/if}
    </div>

    {#if newChatPlacement.handoff}
      <!-- "Continue in another harness": loaded only when one is pending. -->
      {#await loadHandoffBanner() then banner}<banner.default />{/await}
    {/if}
    <!-- A handoff replaces the draft: the composer remounts to read it. -->
    {#key newChatPlacement.epoch}
      <NewChatComposer bind:this={composer} {onTrust} />
    {/key}
  </div>
</section>

<style>
  .home {
    height: 100%;
    overflow-y: auto;
  }
  .home__inner {
    width: min(760px, calc(100% - 48px));
    margin: 0 auto;
    /* Low enough that the list a space opens (up to 360px) fits above the composer. */
    padding: clamp(40px, 34vh, 360px) 0 var(--piui-space-12);
  }
  /* A short window has no room to spare: the menu then shrinks or opens below the composer. */
  @media (max-height: 520px) {
    .home__inner { padding-top: clamp(24px, 14vh, 140px); }
  }
  @media (max-width: 640px) {
    .home--remote .home__inner { width: calc(100% - 24px); padding-block: clamp(24px, 9dvh, 72px) var(--piui-space-6); }
  }
  .hero {
    display: grid;
    justify-items: center;
    gap: var(--piui-space-3);
    margin-bottom: var(--piui-space-7);
    text-align: center;
  }
  h1 {
    margin: 0;
    font-size: var(--piui-text-3xl);
    font-weight: var(--piui-weight-semibold);
    letter-spacing: -0.02em;
  }
  .hero__hint {
    margin: 0;
    color: var(--piui-text-muted);
  }
  .link {
    padding: 0;
    border: 0;
    background: transparent;
    color: var(--piui-accent);
  }
  .home--phone .home__inner {
    display: flex; flex-direction: column; height: 100%; min-width: 0;
    width: 100%; padding: 0 14px 9px; box-sizing: border-box;
  }
  .home--phone .hero {
    display: flex; flex: 1; flex-direction: column; align-items: flex-start;
    justify-content: safe center; min-height: 0; overflow: auto;
    margin: 0; padding: 14px 10px; text-align: start; gap: 0;
  }
  .device-link {
    display: block; flex: none; width: min(245px, 100%); height: clamp(58px, 15dvh, 102px);
    background: var(--piui-accent); mask: url('../nano/remote-device-link.svg') left center / contain no-repeat;
    margin-bottom: clamp(12px, 3dvh, 25px);
  }
  .home--phone h1 {
    max-width: min-content; font-size: clamp(54px, 18vw, 84px); line-height: .94;
    font-weight: 680; letter-spacing: -.075em;
  }
  .cursor { display: inline-block; width: .34em; height: .105em; margin-left: .08em; background: var(--piui-accent); }
  .hero__agent {
    display: inline-flex; align-items: center; gap: 6px; min-height: 40px;
    margin-top: 7px; padding: 0; border: 0; background: none; color: var(--piui-text-muted);
    font: 500 12px/1.3 var(--piui-font-mono); cursor: pointer;
  }
  .hero__agent :global(svg) { color: var(--piui-accent); }
  .home--phone .hero__hint { margin: 6px 0; font-size: var(--piui-text-sm); }
  @media (max-height: 520px) {
    .home--phone .hero { padding-block: 6px; }
    .device-link { display: none; }
    .home--phone h1 { max-width: none; font-size: 32px; }
  }
</style>
