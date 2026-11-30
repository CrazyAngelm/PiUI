<script lang="ts">
  import FileArchive from '@lucide/svelte/icons/file-archive';
  import MessageSquareShare from '@lucide/svelte/icons/message-square-share';
  import X from '@lucide/svelte/icons/x';
  import { language, t } from '../../features/locale/language';
  import type { NanoWebDialogOfferV1, NanoWebDialogV1 } from '../../../../../contracts/nano-web-dialog-v1';
  import { Spinner } from '../../lib/ui';
  import { webDialogOfferTime, type WebDialogSource } from './webDialogStart';

  interface Props {
    /** The dialog this chat will continue; none until the person has chosen one. */
    dialog: NanoWebDialogV1 | undefined;
    /** Where the chosen dialog came from. */
    source: WebDialogSource;
    /** The native chooser, the download or the verification is running. */
    opening: boolean;
    /** The offers waiting for this computer; `undefined` until the person asked for them. */
    offers: readonly NanoWebDialogOfferV1[] | undefined;
    /** The offers are being fetched. */
    loadingOffers: boolean;
    disabled: boolean;
    /** The fallback: the person's own exported ZIP. */
    onChoose: () => void;
    /** Asks the host for the offers; nothing is downloaded. */
    onShowOffers: () => void;
    onHideOffers: () => void;
    /** The person's explicit choice of one offer. */
    onAccept: (offer: NanoWebDialogOfferV1) => void;
    onRemove: () => void;
  }
  let { dialog, source, opening, offers, loadingOffers, disabled, onChoose, onShowOffers, onHideOffers, onAccept, onRemove }: Props = $props();
</script>

<div class="dialog-row" role="group" aria-label={$t('Continue a saved Web dialog…')}>
  {#if dialog}
    <span class="dialog-row__chip" role="status">
      {#if source === 'web'}
        <MessageSquareShare size={13} aria-hidden="true" />
        <span>{$t('Continue with context: {0} messages, {1} files', [dialog.messages, dialog.attachments])}</span>
      {:else}
        <FileArchive size={13} aria-hidden="true" />
        <span>{$t('Saved Web dialog: {0} messages, {1} files', [dialog.messages, dialog.attachments])}</span>
      {/if}
    </span>
    <button type="button" class="dialog-row__remove" {disabled} onclick={onRemove} aria-label={$t('Remove the saved Web dialog')} title={$t('Remove the saved Web dialog')}>
      <X size={13} aria-hidden="true" />
    </button>
  {:else}
    <button type="button" class="dialog-row__choose" disabled={disabled || opening || loadingOffers} aria-busy={loadingOffers || undefined} aria-expanded={offers !== undefined} onclick={offers === undefined ? onShowOffers : onHideOffers}>
      {#if loadingOffers}<Spinner size={12} />{:else}<MessageSquareShare size={13} aria-hidden="true" />{/if}
      <span>{$t('From Nano Web…')}</span>
    </button>
    <button type="button" class="dialog-row__choose" disabled={disabled || opening} aria-busy={opening || undefined} onclick={onChoose}>
      {#if opening}<Spinner size={12} />{:else}<FileArchive size={13} aria-hidden="true" />{/if}
      <span>{$t('From archive…')}</span>
    </button>
  {/if}
</div>

{#if !dialog && offers !== undefined}
  <div class="dialog-offers" role="group" aria-label={$t('Continue with context')}>
    <span class="dialog-offers__caption">{$t('Continue with context')}</span>
    {#if offers.length === 0}
      <span class="dialog-offers__empty" role="status">{$t('No Web dialogs are waiting for this computer.')}</span>
    {:else}
      <ul class="dialog-offers__list">
        {#each offers as offer (offer.transferId)}
          {@const when = webDialogOfferTime(offer.createdAt, $language)}
          <li>
            <button
              type="button"
              class="dialog-offers__item"
              disabled={disabled || opening}
              aria-label={$t('Continue with context: Web dialog from {0}', [when])}
              onclick={() => onAccept(offer)}
            >
              <MessageSquareShare size={13} aria-hidden="true" />
              <span>{$t('Web dialog from {0}', [when])}</span>
              {#if offer.workspaceName}<span class="dialog-offers__note">{offer.workspaceName}</span>{/if}
              {#if offer.opened}<span class="dialog-offers__note">{$t('already opened on this computer')}</span>{/if}
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  </div>
{/if}

<style>
  .dialog-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 6px;
    margin: var(--piui-space-2) 4px 0;
    color: var(--piui-text-muted);
    font-size: var(--piui-text-sm);
  }
  .dialog-row__chip,
  .dialog-row__choose,
  .dialog-row__remove,
  .dialog-offers__item {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 2px 8px;
    border: 1px solid var(--piui-border-subtle);
    border-radius: var(--piui-radius-sm);
    background: transparent;
    color: var(--piui-text-muted);
    font: inherit;
  }
  .dialog-row__choose:hover:not(:disabled),
  .dialog-row__remove:hover:not(:disabled),
  .dialog-offers__item:hover:not(:disabled) {
    background: var(--piui-hover);
    color: var(--piui-text);
  }
  .dialog-row__choose:focus-visible,
  .dialog-row__remove:focus-visible,
  .dialog-offers__item:focus-visible {
    outline: 2px solid var(--piui-focus);
    outline-offset: 1px;
  }
  .dialog-row__choose:disabled,
  .dialog-row__remove:disabled,
  .dialog-offers__item:disabled {
    opacity: 0.55;
  }
  .dialog-row__remove {
    padding: 2px 4px;
  }
  .dialog-offers {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin: var(--piui-space-2) 4px 0;
    color: var(--piui-text-muted);
    font-size: var(--piui-text-sm);
  }
  .dialog-offers__caption {
    font-weight: 600;
    color: var(--piui-text);
  }
  .dialog-offers__list {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 4px;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .dialog-offers__note {
    color: var(--piui-text-muted);
  }
</style>
