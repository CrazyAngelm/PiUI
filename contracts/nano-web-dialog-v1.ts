/**
 * Local main-window IPC for continuing a saved personal Nano Web dialog.
 * The command is excluded from Nano Web remote dispatch: it opens a native file
 * chooser on this computer.
 *
 * The host shows the native chooser, so no archive path crosses this boundary.
 * The shipped Nano Harness importer verifies the exported ZIP and every file's
 * SHA-256 and writes a fresh private copy. The host registers that copy as a
 * **restricted** project: the existing project-trust review still decides
 * whether an agent may work in it. Nothing starts a model, a shell or a Nano
 * request. A signed-out application and safe mode are refused before the
 * chooser opens.
 */
export const NANO_WEB_DIALOG_IMPORT_COMMAND = 'nano_web_dialog_import_v1';

export type NanoWebDialogErrorV1 = 'safe-mode' | 'sign-in-required' | 'busy' | 'invalid-archive' | 'unavailable';

export interface NanoWebDialogV1 {
  /** The restricted project that holds the verified copy. */
  readonly workspaceId: string;
  readonly messages: number;
  /** Attachment files restored byte for byte inside the copy. */
  readonly attachments: number;
  /**
   * The reference block for the first request of the new chat, built by the
   * host from the verified copy: the exact file list and the recent transcript,
   * framed as historical data. It is message text, not a system instruction.
   * It contains no path and no source dialog id.
   */
  readonly context: string;
}

/** The command answers `null` when the person cancels the chooser. */
export type NanoWebDialogImportResultV1 = NanoWebDialogV1 | null;

/**
 * Incoming Web context: a dialog the person handed to *this* device in Nano
 * Web (`GET /api/desktop/v1/context-transfers`, see `nano-context-transfer-v1.ts`).
 * Both commands are local main-window IPC, excluded from Nano Web remote
 * dispatch, and make no network call in safe mode or while signed out.
 *
 * The host lists only the offers of the account's selected workspace and takes
 * the one the person chose by **both** `transferId` and `workspaceId`; no
 * address, path, archive or token crosses this boundary. The archive goes to a
 * temporary private file, through the same verified importer and restricted
 * project as the file chooser above, and the file is deleted on every outcome.
 * The server is told only after the import was recorded durably, and a lost
 * confirmation never imports a second copy.
 */
export const NANO_WEB_DIALOG_OFFERS_COMMAND = 'nano_web_dialog_offers_v1';
export const NANO_WEB_DIALOG_ACCEPT_COMMAND = 'nano_web_dialog_accept_v1';

export interface NanoWebDialogOfferV1 {
  /** `ctr_` followed by 22 base64url characters. */
  readonly transferId: string;
  readonly workspaceId: string;
  /** The selected account workspace's name, for the list. */
  readonly workspaceName: string;
  /** RFC 3339 UTC. */
  readonly createdAt: string;
  /** RFC 3339 UTC. */
  readonly expiresAt: string;
  /** A copy of this offer is already on this computer; only its confirmation is outstanding. */
  readonly opened: boolean;
}

/** The `request` argument of `nano_web_dialog_accept_v1`. */
export interface NanoWebDialogAcceptRequestV1 {
  readonly transferId: string;
  readonly workspaceId: string;
}

/** {@link NanoWebDialogV1} plus whether the server has been told. */
export interface NanoWebDialogAcceptedV1 extends NanoWebDialogV1 {
  /**
   * `false`: the copy is saved and usable, but the server has not confirmed it
   * yet. Choosing the same offer again repeats only the confirmation.
   */
  readonly acknowledged: boolean;
}

export type NanoWebDialogTransferErrorV1 =
  | NanoWebDialogErrorV1
  /** The offer is gone, expired, or not this device's for this workspace. */
  | 'not-found'
  /** The dialog is busy on the server; try again later. */
  | 'dialog-busy'
  | 'empty-dialog'
  /** The archive does not fit the free space of this computer. */
  | 'too-large'
  | 'offline';
