import type {
  NanoWebDialogAcceptedV1,
  NanoWebDialogOfferV1,
  NanoWebDialogTransferErrorV1,
  NanoWebDialogV1,
} from '../../../../../contracts/nano-web-dialog-v1';
import type { HarnessKind, PermissionMode } from '../../../../../contracts/workspace-v15';
import {
  NANO_WEB_DIALOG_TRANSFER_ERROR_COPY,
  NanoWebDialogOperationError,
  nanoWebDialog,
} from '../../host-api/nanoWebDialogClient';

/**
 * What the new-chat composer picks for a saved Web dialog: a plain Nano chat
 * with the read-only tools. Read-only is the permission the Nano lane maps to
 * `--tools read,grep,find,ls`, so the agent can read the copy in the project
 * folder and nothing else; a shell or an edit needs the person's own later
 * choice. The model is never chosen here: the composer's own picker decides,
 * as for any chat. The incoming Web context uses the same selection: it never
 * raises the permission above what the saved-archive path gets.
 */
export const WEB_DIALOG_SELECTION: { readonly harness: HarnessKind; readonly permissionMode: PermissionMode } = {
  harness: 'nano',
  permissionMode: 'read-only',
};

export interface WebDialogOffer {
  /** A remote browser cannot open a native chooser on the desktop. */
  readonly remote: boolean;
  readonly safeMode: boolean;
  readonly signedIn: boolean;
  /** The Nano agent is installed and ready in this build. */
  readonly nanoAvailable: boolean;
}

/** The entry is shown only where the whole path can work; a signed-out application never reaches Nano. */
export function webDialogOffered(state: WebDialogOffer): boolean {
  return !state.remote && !state.safeMode && state.signedIn && state.nanoAvailable;
}

/** The host's verified reference block, then the person's own message. Nothing else is added. */
export function firstWebDialogRequest(dialog: Pick<NanoWebDialogV1, 'context'>, typed: string): string {
  return `${dialog.context}\n\n${typed}`;
}

export interface WebDialogPicks {
  readonly workspaceId: string;
  readonly harness: HarnessKind | '';
  /** A saved pipeline, a template or a Fusion pair takes the message instead of the agent. */
  readonly indirect: boolean;
}

/**
 * The dialog belongs to its project and to a direct Nano chat. Changing either
 * drops it, so the context is never sent to another agent or project.
 */
export function webDialogApplies(dialog: Pick<NanoWebDialogV1, 'workspaceId'> | undefined, picks: WebDialogPicks): boolean {
  return dialog !== undefined && dialog.workspaceId === picks.workspaceId
    && picks.harness === WEB_DIALOG_SELECTION.harness && !picks.indirect;
}

/** Where the dialog came from: the person's own ZIP, or a context Nano Web handed to this computer. */
export type WebDialogSource = 'archive' | 'web';

export type WebDialogOutcome =
  | { readonly kind: 'cancelled' }
  | { readonly kind: 'opened'; readonly dialog: NanoWebDialogV1 }
  | { readonly kind: 'failed'; readonly code: NanoWebDialogTransferErrorV1; readonly message: string };

/** Opens the native chooser through the host. Every failure is a value: the caller changes nothing. */
export async function openWebDialog(open: () => Promise<NanoWebDialogV1 | null> = nanoWebDialog.import): Promise<WebDialogOutcome> {
  try {
    const dialog = await open();
    return dialog ? { kind: 'opened', dialog } : { kind: 'cancelled' };
  } catch (error) {
    return failure(error);
  }
}

export type WebDialogOffersOutcome =
  | { readonly kind: 'listed'; readonly offers: readonly NanoWebDialogOfferV1[] }
  | { readonly kind: 'failed'; readonly code: NanoWebDialogTransferErrorV1; readonly message: string };

export type WebDialogAcceptOutcome =
  | { readonly kind: 'opened'; readonly dialog: NanoWebDialogV1; readonly acknowledged: boolean }
  | { readonly kind: 'failed'; readonly code: NanoWebDialogTransferErrorV1; readonly message: string };

function failure(error: unknown): { readonly kind: 'failed'; readonly code: NanoWebDialogTransferErrorV1; readonly message: string } {
  const code = error instanceof NanoWebDialogOperationError ? error.code : 'unavailable';
  return { kind: 'failed', code, message: NANO_WEB_DIALOG_TRANSFER_ERROR_COPY[code] };
}

/** Asks the host which Web dialogs wait for this computer. Every failure is a value. */
export async function loadWebDialogOffers(
  list: () => Promise<readonly NanoWebDialogOfferV1[]> = nanoWebDialog.offers,
): Promise<WebDialogOffersOutcome> {
  try {
    return { kind: 'listed', offers: await list() };
  } catch (error) {
    return failure(error);
  }
}

/**
 * Imports the one offer the person chose. The request names the offer by both
 * its transfer id and its workspace, as listed; nothing else is sent.
 */
export async function acceptWebDialogOffer(
  offer: Pick<NanoWebDialogOfferV1, 'transferId' | 'workspaceId'>,
  accept: (request: { readonly transferId: string; readonly workspaceId: string }) => Promise<NanoWebDialogAcceptedV1> = nanoWebDialog.accept,
): Promise<WebDialogAcceptOutcome> {
  try {
    const { acknowledged, ...dialog } = await accept({ transferId: offer.transferId, workspaceId: offer.workspaceId });
    return { kind: 'opened', dialog, acknowledged };
  } catch (error) {
    return failure(error);
  }
}

/** The moment an offer was made, for the list; an unreadable stamp is shown as it is. */
export function webDialogOfferTime(createdAt: string, locale: string | undefined = undefined): string {
  const at = new Date(createdAt);
  return Number.isNaN(at.getTime()) ? createdAt : at.toLocaleString(locale, { dateStyle: 'medium', timeStyle: 'short' });
}
