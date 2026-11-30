import {
  NANO_WEB_DIALOG_ACCEPT_COMMAND,
  NANO_WEB_DIALOG_IMPORT_COMMAND,
  NANO_WEB_DIALOG_OFFERS_COMMAND,
  type NanoWebDialogAcceptRequestV1,
  type NanoWebDialogAcceptedV1,
  type NanoWebDialogErrorV1,
  type NanoWebDialogOfferV1,
  type NanoWebDialogTransferErrorV1,
  type NanoWebDialogV1,
} from '../../../../contracts/nano-web-dialog-v1';
import { hostInvoke, type HostInvoke } from './transport';

/** Everything that can fail leaves the project, the draft and the settings as they were. */
export const NANO_WEB_DIALOG_ERROR_COPY: Readonly<Record<NanoWebDialogErrorV1, string>> = {
  'safe-mode': 'Safe mode is on, so a saved Web dialog cannot be opened.',
  'sign-in-required': 'Sign in to Nano to continue a saved Web dialog.',
  busy: 'Another saved Web dialog is being opened.',
  'invalid-archive': 'This file is not a complete saved Nano Web dialog. Nothing was changed.',
  unavailable: 'The saved Web dialog could not be opened. Nothing was changed.',
};

/** The incoming Web context adds its own failures; the rest are the file chooser's. */
export const NANO_WEB_DIALOG_TRANSFER_ERROR_COPY: Readonly<Record<NanoWebDialogTransferErrorV1, string>> = {
  ...NANO_WEB_DIALOG_ERROR_COPY,
  'not-found': 'This Web dialog is no longer waiting for this computer. Nothing was changed.',
  'dialog-busy': 'This Web dialog is busy in Nano Web. Try again in a moment. Nothing was changed.',
  'empty-dialog': 'This Web dialog has no messages yet. Nothing was changed.',
  'too-large': 'This Web dialog does not fit the free space on this computer. Nothing was changed.',
  offline: 'Nano could not be reached. Nothing was changed.',
};

export function nanoWebDialogError(failure: unknown): NanoWebDialogErrorV1 {
  switch (failure) {
    case 'safe-mode': case 'sign-in-required': case 'busy': case 'invalid-archive': return failure;
    default: return 'unavailable';
  }
}

/** Any code of either path; an unknown host answer is `unavailable`. */
export function nanoWebDialogTransferError(failure: unknown): NanoWebDialogTransferErrorV1 {
  switch (failure) {
    case 'not-found': case 'dialog-busy': case 'empty-dialog': case 'too-large': case 'offline': return failure;
    default: return nanoWebDialogError(failure);
  }
}

/** A typed failure; its message is the English copy the interface translates. */
export class NanoWebDialogOperationError extends Error {
  readonly code: NanoWebDialogTransferErrorV1;

  constructor(code: NanoWebDialogTransferErrorV1) {
    super(NANO_WEB_DIALOG_TRANSFER_ERROR_COPY[code]);
    this.name = 'NanoWebDialogOperationError';
    this.code = code;
  }
}

/** The host's answer is checked like any IPC value: `undefined` is a malformed one. */
export function decodeNanoWebDialog(value: unknown): NanoWebDialogV1 | null | undefined {
  if (value === null) return null;
  if (typeof value !== 'object' || Array.isArray(value)) return undefined;
  const { workspaceId, messages, attachments, context } = value as Record<string, unknown>;
  if (typeof workspaceId !== 'string' || !workspaceId || typeof context !== 'string' || !context
    || typeof messages !== 'number' || !Number.isSafeInteger(messages) || messages < 1
    || typeof attachments !== 'number' || !Number.isSafeInteger(attachments) || attachments < 0) {
    return undefined;
  }
  return { workspaceId, messages, attachments, context };
}

const TRANSFER_ID = /^ctr_[A-Za-z0-9_-]{22}$/;

function text(value: unknown): value is string {
  return typeof value === 'string' && value.length > 0;
}

/** One malformed offer refuses the whole answer: the list is never half-trusted. */
export function decodeNanoWebDialogOffers(value: unknown): readonly NanoWebDialogOfferV1[] | undefined {
  if (!Array.isArray(value)) return undefined;
  const offers: NanoWebDialogOfferV1[] = [];
  for (const item of value as unknown[]) {
    if (typeof item !== 'object' || item === null || Array.isArray(item)) return undefined;
    const { transferId, workspaceId, workspaceName, createdAt, expiresAt, opened } = item as Record<string, unknown>;
    if (typeof transferId !== 'string' || !TRANSFER_ID.test(transferId) || !text(workspaceId) || typeof workspaceName !== 'string'
      || !text(createdAt) || !text(expiresAt) || typeof opened !== 'boolean') {
      return undefined;
    }
    offers.push({ transferId, workspaceId, workspaceName, createdAt, expiresAt, opened });
  }
  return offers;
}

export function decodeNanoWebDialogAccepted(value: unknown): NanoWebDialogAcceptedV1 | undefined {
  const dialog = decodeNanoWebDialog(value);
  if (!dialog) return undefined;
  const { acknowledged } = value as Record<string, unknown>;
  if (typeof acknowledged !== 'boolean') return undefined;
  return { ...dialog, acknowledged };
}

export interface NanoWebDialogClient {
  /** Opens the native chooser. `null` means the person cancelled; nothing changed. */
  import(): Promise<NanoWebDialogV1 | null>;
  /** The offers waiting for this computer in the selected workspace. Nothing is downloaded. */
  offers(): Promise<readonly NanoWebDialogOfferV1[]>;
  /** Imports the one offer the person chose, by transfer id and workspace. */
  accept(request: NanoWebDialogAcceptRequestV1): Promise<NanoWebDialogAcceptedV1>;
}

/** The invoke seam lets the UI Lab host answer in tests, as for the Nano account client. */
export function createNanoWebDialogClient(invoke: HostInvoke): NanoWebDialogClient {
  return {
    async import() {
      let answer: unknown;
      try {
        answer = await invoke<unknown>(NANO_WEB_DIALOG_IMPORT_COMMAND);
      } catch (failure) {
        throw new NanoWebDialogOperationError(nanoWebDialogError(failure));
      }
      const decoded = decodeNanoWebDialog(answer);
      if (decoded === undefined) throw new NanoWebDialogOperationError('unavailable');
      return decoded;
    },
    async offers() {
      let answer: unknown;
      try {
        answer = await invoke<unknown>(NANO_WEB_DIALOG_OFFERS_COMMAND);
      } catch (failure) {
        throw new NanoWebDialogOperationError(nanoWebDialogTransferError(failure));
      }
      const decoded = decodeNanoWebDialogOffers(answer);
      if (decoded === undefined) throw new NanoWebDialogOperationError('unavailable');
      return decoded;
    },
    async accept(request) {
      let answer: unknown;
      try {
        answer = await invoke<unknown>(NANO_WEB_DIALOG_ACCEPT_COMMAND, { request: { transferId: request.transferId, workspaceId: request.workspaceId } });
      } catch (failure) {
        throw new NanoWebDialogOperationError(nanoWebDialogTransferError(failure));
      }
      const decoded = decodeNanoWebDialogAccepted(answer);
      if (decoded === undefined) throw new NanoWebDialogOperationError('unavailable');
      return decoded;
    },
  };
}

export const nanoWebDialog: NanoWebDialogClient = createNanoWebDialogClient(hostInvoke);
