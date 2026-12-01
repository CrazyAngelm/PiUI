import type {
  NanoWebDialogAcceptedV1,
  NanoWebDialogOfferV1,
  NanoWebDialogTransferErrorV1,
  NanoWebDialogV1,
} from '../../../../../contracts/nano-web-dialog-v1';
import {
  NANO_WEB_DIALOG_TRANSFER_ERROR_COPY,
  NanoWebDialogOperationError,
  nanoWebDialog,
} from '../../host-api/nanoWebDialogClient';

/** Host actions of a saved or offered Web dialog; the composer loads them with the first one. */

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
