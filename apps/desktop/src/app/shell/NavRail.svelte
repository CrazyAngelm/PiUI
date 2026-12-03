<script lang="ts">
  import MessageSquare from '@lucide/svelte/icons/message-square';
  import PanelLeft from '@lucide/svelte/icons/panel-left';
  import Folder from '@lucide/svelte/icons/folder';
  import Info from '@lucide/svelte/icons/info';
  import X from '@lucide/svelte/icons/x';
  import { remotePhone } from '../nano/remotePhone.svelte';
  import SquarePen from '@lucide/svelte/icons/square-pen';
  import Search from '@lucide/svelte/icons/search';
  import InboxIcon from '@lucide/svelte/icons/inbox';
  import Workflow from '@lucide/svelte/icons/workflow';
  import History from '@lucide/svelte/icons/history';
  import Clock from '@lucide/svelte/icons/clock-3';
  import Ellipsis from '@lucide/svelte/icons/ellipsis';
  import PanelLeftOpen from '@lucide/svelte/icons/panel-left-open';
  import Globe from '@lucide/svelte/icons/globe';
  import { language, t } from '../../features/locale/language';
  import { IconButton, Menu, StatusDot, toasts, type MenuEntry } from '../../lib/ui';
  import { nanoAccount } from '../nano/nanoAccount.svelte';
  import { remoteMode, pipelineSectionAvailable } from '../nano/remoteMode';
  import { desktopAvailable, hostInvoke, hostRemote } from '../../host-api/transport';
  import { SITE_BROWSER_OPEN } from '../../../../../contracts/site-browser-v1';
  import { useWorkspace } from './context';
  import { railCurrent, type RailItem } from './navRail';

  interface Props {
    onSearch: () => void;
    phonePanel?: 'sessions' | 'projects' | 'more';
    onPanel: (panel: 'sessions' | 'projects' | 'more') => void;
    paletteOpen: boolean;
    onNavigate?: () => void;
    /** The sidebar is hidden: the first control brings it back. */
    sidebarHidden?: boolean;
    onShowSidebar?: () => void;
  }
  let { onSearch, phonePanel, onPanel, paletteOpen, onNavigate = () => {}, sidebarHidden = false, onShowSidebar = undefined }: Props = $props();
  const store = useWorkspace();
  const siteBrowserAvailable = !hostRemote && typeof navigator !== 'undefined'
    && (!desktopAvailable || /^(Win|Linux)/.test(navigator.platform));

  // The optional Nano account: read once after first paint, never before.
  $effect(() => nanoAccount.startLater());

  /** Bumped to retry the lazy work-location chunk after a failed load. */
  let accessOpen = $state(false);
  let locationAttempt = $state(0);
  const current = $derived(railCurrent(store.route));
  const inboxCount = $derived(store.inboxApprovals.length);
  let lastChatId = $state('');
  $effect(() => {
    if (store.route.name === 'chat') lastChatId = store.route.sessionId;
    else if (store.route.name === 'home') lastChatId = '';
  });
  function resumeChat(): void {
    onNavigate();
    if (store.route.name === 'chat' || store.route.name === 'home') return;
    if (lastChatId && store.catalog.sessions.some(s => s.id === lastChatId)) void store.openSession(lastChatId);
    else store.goHome();
  }
  const running = $derived(store.runningSessions.some((session) => session.runId));
  /** Session history of the current project, else the first available folder (same rule as the palette). */
  const historyWorkspaceId = $derived(store.selectedWorkspaceId || (store.catalog.workspaces.find((item) => !item.missing)?.id ?? ''));

  function go(action: () => void): void {
    action();
    onNavigate();
  }

  function openBrowser(): void {
    if (!desktopAvailable) {
      window.open('/browser.html', '_blank', 'noopener');
      return;
    }
    void hostInvoke<void>(SITE_BROWSER_OPEN, { language: $language })
      .catch(() => toasts.error($t('Could not open the browser.')));
  }

  interface Entry {
    id: RailItem;
    label: string;
    icon: typeof Search;
    shortcut: string | undefined;
    run: () => void;
  }

  const allItems = $derived<Entry[]>([
    { id: 'home', label: $t('New chat'), icon: SquarePen, shortcut: 'Mod+N', run: () => go(() => store.goHome()) },
    { id: 'search', label: $t('Search'), icon: Search, shortcut: 'Mod+K', run: onSearch },
    {
      id: 'inbox',
      label: inboxCount > 0 ? `${$t('Inbox')} ${$t('{0} waiting', [inboxCount])}` : $t('Inbox'),
      icon: InboxIcon,
      shortcut: 'Mod+Shift+I',
      run: () => go(() => store.navigate({ name: 'inbox' })),
    },
    { id: 'pipelines', label: $t('Pipelines'), icon: Workflow, shortcut: undefined, run: () => go(() => store.navigate({ name: 'pipelines', section: 'systems' })) },
    { id: 'runs', label: $t('Runs'), icon: History, shortcut: undefined, run: () => go(() => store.navigate({ name: 'pipelines', section: 'runs' })) },
    { id: 'automations', label: $t('Automations'), icon: Clock, shortcut: undefined, run: () => go(() => store.navigate({ name: 'pipelines', section: 'schedules' })) },
  ]);
  const items = $derived(allItems.filter(({ id }) => {
    if (id === 'pipelines') return pipelineSectionAvailable('systems');
    if (id === 'runs') return pipelineSectionAvailable('runs');
    if (id === 'automations') return pipelineSectionAvailable('schedules');
    return true;
  }));

  const phoneItems = $derived(items.filter(item => item.id !== 'runs' && item.id !== 'automations'));
  const phoneCurrent = $derived(phonePanel === 'sessions' ? 'sessions'
    : phonePanel || accessOpen ? 'more' : paletteOpen ? 'search'
    : store.route.name === 'home' || store.route.name === 'chat' ? 'home'
    : store.route.name === 'inbox' ? 'inbox'
    : store.route.name === 'pipelines' && store.route.section === 'systems' ? 'pipelines' : 'more');

  const more = $derived.by<MenuEntry[]>(() => {
    const entries: MenuEntry[] = (['agents', 'teams', 'pipelines'] as const).filter(pipelineSectionAvailable).map((section) => ({
      label: $t({ agents: 'Agents', teams: 'Teams', pipelines: 'Step lists' }[section]),
      onSelect: () => go(() => store.navigate({ name: 'pipelines', section })),
    }));
    if (remotePhone.current) {
      entries.unshift(
        { label: $t('Projects'), icon: Folder, onSelect: () => onPanel('projects') },
        ...items.filter(item => item.id === 'runs' || item.id === 'automations').map(item => ({ label: item.label, icon: item.icon, onSelect: item.run })),
      );
    }
    const workspaceId = historyWorkspaceId;
    if (workspaceId) {
      if (entries.length) entries.push({ type: 'separator' });
      entries.push({ label: $t('Session history'), onSelect: () => go(() => store.navigate({ name: 'history', workspaceId })) });
    }
    if (remoteMode) {
      if (entries.length) entries.push({ type: 'separator' });
      entries.push({ label: $t(remotePhone.current ? 'About this connection' : 'Remote access details'), icon: Info, onSelect: () => { onNavigate(); accessOpen = true; } });
    }
    return entries;
  });
</script>

{#if remotePhone.current}
  <nav class="remote-dock" aria-label={$t('Main navigation')} style:--sections={phoneItems.length + 1}>
    <button type="button" class="dock-button dock-sessions" class:active={phonePanel === 'sessions'}
      aria-label={$t('Session list')} aria-expanded={phonePanel === 'sessions'} aria-controls={phonePanel === 'sessions' ? 'remote-session-drawer' : undefined}
      data-remote-tab="sessions" onclick={() => onPanel('sessions')}><PanelLeft size={20} /></button>
    {#each phoneItems as item (item.id)}
      <button type="button" class="dock-button" data-remote-tab={item.id} class:active={phoneCurrent === item.id}
        aria-current={phoneCurrent === item.id ? 'page' : undefined} aria-label={item.id === 'home' ? $t('Chat') : item.label}
        onclick={item.id === 'home' ? resumeChat : item.id === 'search' ? () => go(onSearch) : item.run}>
        {#if item.id === 'home'}<MessageSquare size={23} />{:else}<item.icon size={23} />{/if}
        {#if item.id === 'inbox' && inboxCount > 0}<span class="rail__count" aria-hidden="true">{inboxCount}</span>{/if}
      </button>
    {/each}
    <button type="button" class="dock-button" data-remote-tab="more" class:active={phoneCurrent === 'more'}
      aria-label={$t('More')} aria-expanded={phonePanel === 'more'} aria-controls={phonePanel === 'more' ? 'remote-more' : undefined}
      onclick={() => onPanel('more')}><Ellipsis size={23} /></button>
  </nav>
  {#if phonePanel === 'more'}
    <section class="remote-more" id="remote-more" aria-labelledby="remote-more-title">
      <header><h2 id="remote-more-title" tabindex="-1" data-remote-panel-heading>{$t('More')}</h2>
        <button type="button" aria-label={$t('Close')} onclick={() => onPanel('more')}><X size={18} /></button>
      </header>
      {#each more as entry}
        {#if entry.type === 'separator'}<hr />
        {:else if entry.type !== 'label'}
          <button type="button" disabled={entry.disabled} onclick={entry.onSelect}>
            {#if entry.icon}<entry.icon size={17} />{/if}{entry.label}
          </button>
        {/if}
      {/each}
    </section>
  {/if}
{:else}
<nav class="rail" aria-label={$t('Main navigation')}>
  {#if sidebarHidden}
    <span class="rail__cell">
      <IconButton size="lg" label={$t('Show sidebar')} shortcut="Mod+B" tooltipSide="right" onclick={() => onShowSidebar?.()}>
        <PanelLeftOpen />
      </IconButton>
    </span>
  {/if}
  {#each items as item (item.id)}
    <span class="rail__cell">
      <IconButton
        size="lg"
        label={item.label}
        shortcut={item.shortcut}
        tooltipSide="right"
        aria-current={current === item.id ? 'page' : undefined}
        onclick={item.run}
      >
        <item.icon />
      </IconButton>
      {#if item.id === 'inbox' && inboxCount > 0}
        <span class="rail__count" aria-hidden="true">{inboxCount}</span>
      {:else if item.id === 'runs' && running}
        <span class="rail__dot"><StatusDot status="running" /></span>
      {/if}
    </span>
  {/each}
  {#if siteBrowserAvailable && !store.safeMode}
    <span class="rail__cell">
      <IconButton size="lg" label={$t('Browser')} tooltipSide="right" onclick={openBrowser}><Globe /></IconButton>
    </span>
  {/if}
  {#if more.length}
    <Menu side="right" align="end" items={more}>
      {#snippet trigger(props)}
        <IconButton size="lg" label={$t('More')} tooltip={false} title={$t('More')} {...props}><Ellipsis /></IconButton>
      {/snippet}
    </Menu>
  {/if}
  {#if nanoAccount.canUseCloud && !remoteMode}
    <div class="rail__end">
      <!-- Never needed at first paint; its own chunk keeps the first-paint budget. -->
      {#key locationAttempt}
        {#await import('../nano/WorkLocation.svelte') then location}
          <location.default />
        {:catch}
          <IconButton size="lg" label={$t('Try again')} onclick={() => (locationAttempt += 1)}><History /></IconButton>
        {/await}
      {/key}
    </div>
  {/if}
</nav>
{/if}

{#if accessOpen}
  {#await import('../nano/RemoteAccessDetails.svelte') then details}
    <details.default bind:open={accessOpen} />
  {/await}
{/if}

<style>
  .rail {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 2px;
    height: 100%;
    min-height: 0;
    padding: var(--piui-space-2) 0;
    overflow-y: auto;
    scrollbar-width: none;
    background: var(--piui-bg-raised);
    border-right: 1px solid var(--piui-border-subtle);
  }
  .remote-dock {
    grid-area: 2 / 1; display: grid; grid-template-columns: 42px repeat(var(--sections), minmax(0, 1fr));
    box-sizing: border-box; height: 48px; margin: 0 env(safe-area-inset-right) env(safe-area-inset-bottom) env(safe-area-inset-left);
    overflow: hidden; border: 1px solid var(--piui-border); border-radius: 0 8px 8px 0; background: var(--piui-bg-raised);
  }
  .dock-button {
    display: grid; place-items: center; position: relative; width: 100%; height: 100%; min-width: 0; padding: 0;
    border: 0; border-radius: 0; background: transparent; color: var(--piui-text-muted);
  }
  .dock-sessions { background: var(--piui-surface-1); border-inline-end: 1px solid var(--piui-border); }
  .dock-button.active { background: var(--piui-selected); color: var(--piui-accent); }
  .dock-button:focus-visible { outline-offset: -3px; }
  .remote-more {
    grid-area: 1 / 1 / 2 / 2; position: absolute; inset: auto 0 0; z-index: var(--piui-z-overlay);
    max-height: 100%; padding: 10px 20px; overflow: auto; overscroll-behavior: contain;
    background: var(--piui-bg-raised); box-shadow: var(--piui-shadow-2); border: 1px solid var(--piui-border);
    border-radius: 22px 22px 0 0;
  }
  .remote-more header { display: flex; align-items: center; justify-content: space-between; }
  .remote-more h2 { font-size: 22px; outline: none; }
  .remote-more button {
    width: 100%; display: flex; align-items: center; gap: 10px; min-height: 44px; padding: 6px 0;
    color: var(--piui-text); border: 0; background: transparent; text-align: start;
  }
  .remote-more header button { width: 44px; justify-content: center; }
  .remote-more hr { margin: 4px 0; border: 0; border-top: 1px solid var(--piui-border-subtle); }
  .remote-more > button:last-child { font-size: var(--piui-text-sm); color: var(--piui-text-muted); }
  .rail__cell {
    position: relative;
    display: inline-flex;
  }
  .rail :global(.icon-btn svg) {
    width: 18px;
    height: 18px;
  }
  .rail :global(.icon-btn[aria-current='page']) {
    background: var(--piui-selected);
    color: var(--piui-text);
  }
  /* The rail is narrower than the default focus ring offset allows. */
  .rail :global(.icon-btn:focus-visible) {
    outline-offset: 1px;
  }
  .rail__count {
    position: absolute;
    top: 1px;
    right: 1px;
    min-width: 16px;
    padding: 0 4px;
    border-radius: var(--piui-radius-full);
    background: var(--piui-action);
    color: var(--piui-action-ink);
    font-size: var(--piui-text-xs);
    font-weight: var(--piui-weight-semibold);
    line-height: 16px;
    text-align: center;
    pointer-events: none;
  }
  .rail__dot {
    position: absolute;
    top: 6px;
    right: 6px;
    display: inline-flex;
    pointer-events: none;
  }
  .rail__end {
    display: flex;
    flex-direction: column;
    align-items: center;
    margin-top: auto;
    padding-top: var(--piui-space-2);
    border-top: 1px solid var(--piui-border-subtle);
  }
</style>
