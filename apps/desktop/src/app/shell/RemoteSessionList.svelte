<script lang="ts">
  import { tick } from 'svelte';
  import SquarePen from '@lucide/svelte/icons/square-pen';
  import { language, t } from '../../features/locale/language';
  import { sortedSessions } from '../../features/workspace/workspaceState';
  import { parseTimestamp } from '../../host-api/projectsClient';
  import type { WorkspaceSession } from '../../../../../contracts/workspace-v15';
  import { useWorkspace } from './context';

  let { onNavigate }: { onNavigate: () => void } = $props();
  const store = useWorkspace();
  const groups = $derived.by(() => {
    const locale = $language;
    const today = new Date();
    const yesterday = new Date(today);
    yesterday.setDate(today.getDate() - 1);
    const dayFormat = new Intl.DateTimeFormat(locale, { dateStyle: 'medium' });
    const timeFormat = new Intl.DateTimeFormat(locale, { hour: '2-digit', minute: '2-digit' });
    const days = new Map<string, { session: WorkspaceSession; time: string }[]>();
    for (const session of sortedSessions(store.catalog.sessions.filter(item => !item.runId))) {
      const at = new Date(parseTimestamp(session.updatedAt));
      const valid = Number.isFinite(at.getTime());
      const date = at.toDateString();
      const day = !valid ? '' : date === today.toDateString() ? $t('Today') : date === yesterday.toDateString() ? $t('Yesterday') : dayFormat.format(at);
      let entries = days.get(day);
      if (!entries) { entries = []; days.set(day, entries); }
      entries.push({ session, time: valid ? timeFormat.format(at) : '' });
    }
    return [...days.entries()];
  });
  const workspaceNames = $derived(new Map(store.catalog.workspaces.map(item => [item.id, store.workspaceName(item, $t('Personal chats'))])));
  function pick(id: string): void {
    onNavigate();
    if (id !== store.selectedSessionId) void store.openSession(id);
    void tick().then(() => document.getElementById('main')?.focus({ preventScroll: true }));
  }
</script>

<aside aria-labelledby="mobile-sessions-title">
  <h2 id="mobile-sessions-title" tabindex="-1" data-remote-panel-heading>{$t('Session list')}</h2>
  <div class="list">
    {#each groups as [day, entries] (day)}
      {#if day}<h3>{day}</h3>{/if}
      {#each entries as { session, time } (session.id)}
        <button class="session" type="button" title={session.title} aria-label={session.title} aria-current={session.id === store.selectedSessionId ? 'page' : undefined} onclick={() => pick(session.id)}>
          <span class="title">{session.title}</span><time>{time}</time>
          {#if workspaceNames.get(session.workspaceId)}<small>{workspaceNames.get(session.workspaceId)}</small>{/if}
        </button>
      {/each}
    {:else}
      <p>{store.catalogLoading ? $t('Loading…') : $t('No chats yet')}</p>
    {/each}
  </div>
  <footer>
    <button type="button" class="compose" aria-label={$t('New chat')} title={$t('New chat')} onclick={() => { onNavigate(); store.goHome(); }}><SquarePen size={20} /></button>
  </footer>
</aside>

<style>
  aside { height: 100%; display: flex; flex-direction: column; min-height: 0; }
  h2 { margin: 14px 15px 0; font-size: 26px; font-weight: 650; letter-spacing: -.045em; outline: 0; }
  .list { flex: 1; min-height: 0; overflow: auto; padding: 0 15px; overscroll-behavior: contain; }
  h3 { margin: 23px 0 6px; color: var(--piui-text-muted); font: 500 12px/1.4 var(--piui-font-mono); }
  p { color: var(--piui-text-muted); }
  .session {
    display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: 4px 6px; width: 100%; min-height: 48px;
    align-items: center; padding: 10px 0; border: 0; border-bottom: 1px solid var(--piui-border-subtle);
    background: transparent; text-align: start; color: var(--piui-text);
  }
  .session[aria-current='page'] .title { color: var(--piui-accent); }
  .title, small { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .title { font-size: 14px; font-weight: 600; }
  time { font: 11px/1.4 var(--piui-font-mono); color: var(--piui-text-muted); }
  small { grid-column: 1 / -1; color: var(--piui-text-muted); font-size: 12px; }
  footer { display: flex; justify-content: flex-end; padding: 8px 12px; }
  .compose {
    display: grid; place-items: center; width: 44px; height: 44px; border-radius: 12px;
    background: var(--piui-selected); color: var(--piui-accent); border: 1px solid var(--piui-border);
  }
</style>
