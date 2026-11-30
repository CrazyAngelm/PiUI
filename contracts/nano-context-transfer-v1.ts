/**
 * Web -> Nano context transfer, wire contract of the native clients (Nano
 * Desktop and the headless CLI). Rust: `crates/piui-nano/src/context_transfers.rs`.
 * Server: `NanoDesktopContextTransferController`.
 *
 * Only the Rust host speaks it, with the account's own bearer. The WebView
 * never receives the archive, a download address or a token; it may be shown
 * the offers (`NanoContextTransferOfferV1`) and nothing else.
 *
 * - `GET  /api/desktop/v1/context-transfers` lists the offers waiting for this
 *   device ({@link NanoContextTransferListV1}).
 * - `GET  /api/desktop/v1/context-transfers/{transferId}/archive` streams the
 *   ZIP `nano-web-dialog-transfer-v1` (`application/zip`, no content encoding).
 *   It repeats until the offer is acknowledged or expires.
 * - `POST /api/desktop/v1/context-transfers/{transferId}/ack` (204) is sent only
 *   after the archive was imported successfully; a repeat is a success.
 *
 * A refused request answers the server's `NanoErrorBodyV1`. The codes below
 * are outside its closed `NanoServerErrorCodeV1` set.
 *
 * A signed-out application and safe mode make none of these calls.
 */

export const NANO_CONTEXT_TRANSFER_PATH = '/api/desktop/v1/context-transfers' as const;
export const NANO_CONTEXT_TRANSFER_KIND = 'dialog-continuation' as const;
/** The archive schema `nano/import-web-dialog.js` accepts. */
export const NANO_CONTEXT_TRANSFER_SCHEMA = 'nano-web-dialog-transfer-v1' as const;
export const NANO_CONTEXT_TRANSFER_ARCHIVE_TYPE = 'application/zip' as const;

/** `ctr_` followed by 22 base64url characters (26 in all). */
export type NanoContextTransferIdV1 = `ctr_${string}`;

export interface NanoContextTransferOfferV1 {
  readonly transferId: NanoContextTransferIdV1;
  /** A client skips an offer of another kind. */
  readonly kind: typeof NANO_CONTEXT_TRANSFER_KIND;
  /** A client skips an offer of another schema. */
  readonly schema: typeof NANO_CONTEXT_TRANSFER_SCHEMA;
  readonly workspaceId: string;
  /** RFC 3339 UTC. */
  readonly createdAt: string;
  /** RFC 3339 UTC. */
  readonly expiresAt: string;
  /** The archive was delivered completely once and awaits its acknowledgement. */
  readonly delivered: boolean;
}

export interface NanoContextTransferListV1 {
  readonly transfers: readonly NanoContextTransferOfferV1[];
}

/**
 * `transfer_not_found` 404, `dialog_busy` 409 (retry later), `empty_dialog` 422,
 * `transfer_not_delivered` 409 (acknowledged before the archive was delivered).
 */
export type NanoContextTransferErrorCodeV1 =
  | 'transfer_not_found'
  | 'dialog_busy'
  | 'empty_dialog'
  | 'transfer_not_delivered';
