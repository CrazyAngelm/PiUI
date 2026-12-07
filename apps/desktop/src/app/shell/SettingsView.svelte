<script lang="ts">
  import { tick } from 'svelte';
  import X from '@lucide/svelte/icons/x';
  import SlidersHorizontal from '@lucide/svelte/icons/sliders-horizontal';
  import Bot from '@lucide/svelte/icons/bot';
  import FolderCog from '@lucide/svelte/icons/folder-cog';
  import Keyboard from '@lucide/svelte/icons/keyboard';
  import Bell from '@lucide/svelte/icons/bell';
  import Mic from '@lucide/svelte/icons/mic';
  import SquareSlash from '@lucide/svelte/icons/square-slash';
  import Info from '@lucide/svelte/icons/info';
  import UserRound from '@lucide/svelte/icons/user-round';
  import ShieldCheck from '@lucide/svelte/icons/shield-check';
  import ShieldAlert from '@lucide/svelte/icons/shield-alert';
  import Plus from '@lucide/svelte/icons/plus';
  import Puzzle from '@lucide/svelte/icons/puzzle';
  import Power from '@lucide/svelte/icons/power';
  import GitBranch from '@lucide/svelte/icons/git-branch';
  import WorktreesSettings from '../worktrees/WorktreesSettings.svelte';
  import AttentionSettings from '../settings/AttentionSettings.svelte';
  import BackgroundSettings from '../settings/BackgroundSettings.svelte';
  import DictationSettings from '../settings/DictationSettings.svelte';
  import MacrosSettings from '../settings/MacrosSettings.svelte';
  import { t, language, setLanguage, type Language } from '../../features/locale/language';
  import type { Preferences } from '../../host-api/types';
  import type { WorkspaceSummary } from '../../../../../contracts/workspace-v15';
  import { Badge, Button, IconButton, Kbd, Segmented, Switch } from '../../lib/ui';
  import { interactiveAnswers } from '../interactive/interactiveAnswers.svelte';
  import { sessionLinks } from '../links/sessionLinks.svelte';
  import { remoteMode } from '../nano/remoteMode';
  import type { SettingsSection } from '../workspaceStore.svelte';
  import ExtensionsSettings from '../settings/ExtensionsSettings.svelte';
  import HarnessesSettings from '../settings/HarnessesSettings.svelte';
  import AboutSettings from '../settings/AboutSettings.svelte';
  import NanoAccountSettings from '../settings/NanoAccountSettings.svelte';
  import Blocks from '@lucide/svelte/icons/blocks';
  import PluginsSettings from '../plugins/PluginsSettings.svelte';
  import PluginThemeRow from '../plugins/PluginThemeRow.svelte';
  import { useWorkspace } from './context';
  import { stylePreference, type BuiltinStyle } from '../../styles/stylePreference.svelte';

  interface Props {
    section: SettingsSection;
    onTrust: (workspace: WorkspaceSummary) => void;
  }
  let { section, onTrust }: Props = $props();
  const store = useWorkspace();
  let receiveWorkOpen = $state(false);
  $effect(() => { if (section === 'general') { void interactiveAnswers.load(); void sessionLinks.loadSettings(); } });

  const sections: { id: SettingsSection; label: string; icon: typeof Info }[] = [
    { id: 'general', label: 'General', icon: SlidersHorizontal },
    { id: 'nano', label: 'Nano account', icon: UserRound },
    { id: 'harnesses', label: 'Harnesses', icon: Bot },
    { id: 'extensions', label: 'Extensions', icon: Puzzle },
    { id: 'plugins', label: 'Plugins', icon: Blocks },
    { id: 'projects', label: 'Projects', icon: FolderCog },
    { id: 'worktrees', label: 'Worktrees', icon: GitBranch },
    { id: 'background', label: 'Background', icon: Power },
    { id: 'notifications', label: 'Notifications', icon: Bell },
    { id: 'macros', label: 'Macros', icon: SquareSlash },
    { id: 'dictation', label: 'Dictation', icon: Mic },
    { id: 'shortcuts', label: 'Shortcuts', icon: Keyboard },
    { id: 'about', label: 'About', icon: Info },
  ];

  async function closeSettings(): Promise<void> {
    store.closeSettings();
    await tick();
    document.getElementById('main')?.focus();
  }

  function update<K extends keyof Preferences>(key: K, value: Preferences[K]): void {
    void store.savePreferences({ ...store.preferences, [key]: value });
  }

  interface Shortcut {
    /** One or more alternatives, each rendered as its own key cap. */
    keys: string[];
    label: string;
  }
  // Board keys mirror boardKeyboard.ts; its Escape is the general one above.
  const shortcutGroups: { title: string | undefined; items: Shortcut[] }[] = [
    {
      title: undefined,
      items: [
        { keys: ['Mod+N'], label: 'New chat' },
        { keys: ['Mod+K'], label: 'Search and commands' },
        { keys: ['Mod+,'], label: 'Settings' },
        { keys: ['Mod+Shift+I'], label: 'Inbox' },
        { keys: ['Mod+F'], label: 'Search this chat' },
        { keys: ['Mod+Shift+G'], label: 'Review changes' },
        { keys: ['Mod+Alt+B'], label: 'Toggle chat details' },
        { keys: ['Mod+B'], label: 'Hide or show the sidebar' },
        { keys: ['Mod+W'], label: 'Close tab' },
        { keys: ['Ctrl+Tab'], label: 'Next tab' },
        { keys: ['F6'], label: 'Next pane' },
        { keys: ['Mod+.'], label: 'Stop the running turn' },
        { keys: ['Enter'], label: 'Send message' },
        { keys: ['Shift+Enter'], label: 'New line in a message' },
        { keys: ['F2'], label: 'Edit the macro at the caret' },
        { keys: ['Escape'], label: 'Close menus and dialogs' },
      ],
    },
    {
      title: 'Board',
      items: [
        { keys: ['↑', '↓', '←', '→'], label: 'Move between cards' },
        { keys: ['Shift+←', 'Shift+→'], label: 'Move a card to another status' },
        { keys: ['Home', 'End'], label: 'First or last card in a column' },
        { keys: ['Enter'], label: 'Open a card' },
        { keys: ['N'], label: 'New card' },
        { keys: ['/'], label: 'Filter cards' },
      ],
    },
  ];
</script>

<section class="settings" aria-labelledby="settings-title">
  <nav class="settings__nav" aria-label={$t('Settings sections')}>
    <div class="settings__title">
      <h1 id="settings-title">{$t('Settings')}</h1>
      <IconButton label={$t('Close settings')} variant="subtle" onclick={closeSettings}><X /></IconButton>
    </div>
    {#each sections as item (item.id)}
      <button
        type="button"
        aria-current={section === item.id ? 'page' : undefined}
        onclick={() => store.navigate({ name: 'settings', section: item.id })}
      >
        <item.icon size={15} />
        <span>{$t(item.label)}</span>
      </button>
    {/each}
  </nav>

  <div class="settings__body">
    {#if section === 'general'}
      <h2>{$t('General')}</h2>
      {#if store.preferencesError}<p class="error" role="alert">{$t(store.preferencesError)}</p>{/if}
      <div class="rows">
        <div class="row">
          <div><strong>{$t('Language')}</strong></div>
          <Segmented
            label={$t('Language')}
            value={$language}
            options={[{ value: 'en', label: 'English' }, { value: 'ru', label: 'Русский' }]}
            onValueChange={(value: Language) => setLanguage(value)}
          />
        </div>
        <div class="row">
          <div>
            <strong>{$t('Interactive answers')}</strong>
            <small>{$t('Applies to chats started after the change.')}</small>
            {#if interactiveAnswers.error}<small role="alert">{$t(interactiveAnswers.error)}</small>{/if}
          </div>
          <Switch
            label={$t('Interactive answers')}
            hideLabel
            checked={interactiveAnswers.enabled}
            disabled={!interactiveAnswers.loaded || interactiveAnswers.readOnly}
            onCheckedChange={(enabled) => void interactiveAnswers.set(enabled)}
          />
        </div>
        {#if !remoteMode}
          <div class="row">
            <div>
              <strong>{$t('Linked chats')}</strong>
              <small>{$t('Agents can start other chats and exchange messages with them.')}</small>
              {#if sessionLinks.settings.error}<small role="alert">{$t(sessionLinks.settings.error)}</small>{/if}
            </div>
            <Switch
              label={$t('Linked chats')}
              hideLabel
              checked={sessionLinks.settings.enabled}
              disabled={!sessionLinks.settings.loaded || sessionLinks.settings.readOnly}
              onCheckedChange={(enabled) => void sessionLinks.setEnabled(enabled)}
            />
          </div>
        {/if}
        <div class="row">
          <div>
            <strong>{$t('Visual style')}</strong>
            {#if stylePreference.sessionOnly}<small role="status">{$t('This style could not be saved. It will last until you close the app.')}</small>{/if}
          </div>
          <Segmented
            label={$t('Visual style')}
            value={stylePreference.value}
            options={[
              { value: 'nano', label: 'Nano' },
              { value: 'chaos', label: 'Chaos' },
            ]}
            onValueChange={(value: BuiltinStyle) => stylePreference.set(value)}
          />
        </div>
        <div class="row">
          <div><strong>{$t('Theme')}</strong></div>
          <Segmented
            label={$t('Theme')}
            value={store.preferences.theme}
            options={[
              { value: 'system', label: $t('System') },
              { value: 'dark', label: $t('Dark') },
              { value: 'light', label: $t('Light') },
            ]}
            onValueChange={(value) => update('theme', value)}
          />
        </div>
        <PluginThemeRow />
        <div class="row">
          <div><strong>{$t('Density')}</strong></div>
          <Segmented
            label={$t('Density')}
            value={store.preferences.density}
            options={[
              { value: 'comfortable', label: $t('Comfortable') },
              { value: 'compact', label: $t('Compact') },
            ]}
            onValueChange={(value) => update('density', value)}
          />
        </div>
        <div class="row">
          <div><strong>{$t('Motion')}</strong></div>
          <Segmented
            label={$t('Motion')}
            value={store.preferences.reducedMotion}
            options={[
              { value: 'system', label: $t('Follow system') },
              { value: 'reduce', label: $t('Reduce') },
            ]}
            onValueChange={(value) => update('reducedMotion', value)}
          />
        </div>
        <div class="row">
          <div><strong>{$t('Chat text size')}</strong></div>
          <Segmented
            label={$t('Chat text size')}
            value={store.preferences.fontSize}
            options={[
              { value: 'small', label: $t('Small') },
              { value: 'medium', label: $t('Medium') },
              { value: 'large', label: $t('Large') },
            ]}
            onValueChange={(value) => update('fontSize', value)}
          />
        </div>
        <div class="row">
          <div><strong>{$t('Conversation width')}</strong></div>
          <Segmented
            label={$t('Conversation width')}
            value={store.preferences.chatWidth}
            options={[
              { value: 'focused', label: $t('Focused') },
              { value: 'centered', label: $t('Centered') },
              { value: 'wide', label: $t('Wide') },
            ]}
            onValueChange={(value) => update('chatWidth', value)}
          />
        </div>
      </div>
    {:else if section === 'nano'}
      <NanoAccountSettings safeMode={store.safeMode} onOpenUpdates={() => store.navigate({ name: 'settings', section: 'about' })} onReceiveWork={() => (receiveWorkOpen = true)} />
      {#if receiveWorkOpen}
        {#await import('./ReceiveNanoWorkDialog.svelte') then dialog}
          <dialog.default onClose={() => (receiveWorkOpen = false)} trustProject={(id) => store.trustProject(id)}
            onReceived={(id) => { receiveWorkOpen = false; void store.openSession(id); }} />
        {/await}
      {/if}
    {:else if section === 'harnesses'}
      <HarnessesSettings
        onOpenNanoAccount={() => store.navigate({ name: 'settings', section: 'nano' })}
        onModelSourcesChange={() => void store.loadCatalog()}
      />
    {:else if section === 'extensions'}
      <ExtensionsSettings safeMode={store.safeMode} />
    {:else if section === 'plugins'}
      <PluginsSettings />
    {:else if section === 'projects'}
      <div class="title-row">
        <h2>{$t('Projects')}</h2>
        <Button size="sm" onclick={() => void store.addProject()} loading={store.addingProject}>
          {#snippet leading()}<Plus />{/snippet}
          {$t('Add project…')}
        </Button>
      </div>
      <p class="lead">{$t('Trust lets agents work on a folder’s files within the permissions of each chat. Trust is not a sandbox.')}</p>
      <div class="cards">
        {#each store.catalog.workspaces.filter((item) => !item.personal) as workspace (workspace.id)}
          <article class="card">
            {#if workspace.trust === 'trusted'}<ShieldCheck size={18} class="ok" />{:else}<ShieldAlert size={18} class="warn" />{/if}
            <div class="card__main">
              <div class="card__title">
                <strong>{workspace.name}</strong>
                {#if workspace.missing}<Badge tone="danger">{$t('Missing')}</Badge>{/if}
                <Badge tone={workspace.trust === 'trusted' ? 'success' : 'warning'}>{workspace.trust === 'trusted' ? $t('Trusted') : $t('Restricted')}</Badge>
              </div>
            </div>
            {#if workspace.trust !== 'trusted' && !workspace.missing}
              <Button size="sm" onclick={() => onTrust(workspace)}>{$t('Review trust…')}</Button>
            {/if}
          </article>
        {:else}
          <p class="muted">{$t('No project folders yet.')}</p>
        {/each}
      </div>
    {:else if section === 'worktrees'}
      <WorktreesSettings />
    {:else if section === 'background'}
      <BackgroundSettings />
    {:else if section === 'notifications'}
      <AttentionSettings />
    {:else if section === 'macros'}
      <MacrosSettings />
    {:else if section === 'dictation'}
      <DictationSettings safeMode={store.safeMode} />
    {:else if section === 'shortcuts'}
      <h2>{$t('Shortcuts')}</h2>
      {#each shortcutGroups as group (group.title ?? '')}
        {#if group.title}<h3>{$t(group.title)}</h3>{/if}
        <div class="rows">
          {#each group.items as shortcut (shortcut.label)}
            <div class="row row--tight">
              <span>{$t(shortcut.label)}</span>
              <span class="keys">{#each shortcut.keys as keys (keys)}<Kbd {keys} />{/each}</span>
            </div>
          {/each}
        </div>
      {/each}
    {:else}
      <AboutSettings safeMode={store.safeMode} />
    {/if}
  </div>
</section>

<style>
  .settings {
    display: grid;
    grid-template-columns: 220px minmax(0, 1fr);
    height: 100%;
    min-height: 0;
  }
  .settings__nav {
    display: grid;
    align-content: start;
    gap: 1px;
    padding: var(--piui-space-6) var(--piui-space-2);
    border-right: 1px solid var(--piui-border-subtle);
  }
  .settings__title {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--piui-space-2);
    padding: 0 var(--piui-space-2);
    margin-bottom: var(--piui-space-3);
  }
  .settings__nav h1 {
    margin: 0;
    font-size: var(--piui-text-xl);
    font-weight: var(--piui-weight-semibold);
  }
  .settings__nav button {
    display: flex;
    align-items: center;
    gap: 10px;
    height: 30px;
    padding: 0 var(--piui-space-2);
    border: 0;
    border-radius: var(--piui-radius-sm);
    background: transparent;
    color: var(--piui-text-muted);
    text-align: left;
  }
  .settings__nav button:hover {
    background: var(--piui-hover);
    color: var(--piui-text);
  }
  .settings__nav button[aria-current='page'] {
    background: var(--piui-selected);
    color: var(--piui-text);
  }
  .settings__body {
    min-height: 0;
    padding: var(--piui-space-6) var(--piui-space-8) var(--piui-space-12);
    overflow-y: auto;
  }
  .settings__body > :global(*) {
    max-width: 720px;
  }
  h2 {
    margin: 0 0 var(--piui-space-4);
    font-size: var(--piui-text-xl);
    font-weight: var(--piui-weight-semibold);
  }
  .title-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }
  .title-row h2 {
    margin: 0;
  }
  .lead {
    margin: var(--piui-space-2) 0 var(--piui-space-4);
    color: var(--piui-text-muted);
    line-height: var(--piui-leading-normal);
  }
  .rows {
    border: 1px solid var(--piui-border-subtle);
    border-radius: var(--piui-radius-md);
    background: var(--piui-bg-raised);
  }
  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--piui-space-4);
    padding: var(--piui-space-3) var(--piui-space-4);
  }
  .row + .row {
    border-top: 1px solid var(--piui-border-subtle);
  }
  .row div {
    display: grid;
    gap: 2px;
  }
  .row small {
    color: var(--piui-text-muted);
    font-size: var(--piui-text-sm);
  }
  .row--tight {
    padding-block: var(--piui-space-2);
  }
  .keys {
    display: inline-flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--piui-space-1);
  }
  h3 {
    margin: var(--piui-space-6) 0 var(--piui-space-2);
    color: var(--piui-text-muted);
    font-size: var(--piui-text-sm);
    font-weight: var(--piui-weight-semibold);
  }
  .cards {
    display: grid;
    gap: var(--piui-space-2);
  }
  .card {
    display: flex;
    align-items: center;
    gap: var(--piui-space-3);
    padding: var(--piui-space-3) var(--piui-space-4);
    border: 1px solid var(--piui-border-subtle);
    border-radius: var(--piui-radius-md);
    background: var(--piui-bg-raised);
  }
  .card__main {
    flex: 1;
    min-width: 0;
  }
  .card__title {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--piui-space-2);
  }
  .card :global(.ok) {
    color: var(--piui-success);
  }
  .card :global(.warn) {
    color: var(--piui-warning);
  }
  .muted {
    color: var(--piui-text-muted);
  }
  .error {
    color: var(--piui-danger);
  }
</style>
