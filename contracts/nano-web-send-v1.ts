/**
 * Local main-window IPC for "Continue in Nano Web": a **copy** of one local
 * chat (its complete user and assistant turns) and the attachments the person
 * approved becomes a new dialog in one of the person's Nano workspaces, which
 * Hermes then opens with that context. Rust: `nano/web_send.rs`, over the
 * account client `piui_nano::context_transfers` (`POST
 * /api/desktop/v1/workspaces/{workspaceId}/context-imports`).
 *
 * The command is excluded from Nano Web remote dispatch. A signed-out
 * application and safe mode make no account or network call.
 *
 * - Consent: `consent` must be exactly `true`; the interface asks it for this
 *   chat, these files and this workspace. Anything else is refused before the
 *   account or the disk is touched.
 * - Workspace: `workspaceId` must be one of `NanoAccountStatusV1.workspaces`
 *   and is chosen by the person. There is no default and no implicit selected
 *   workspace.
 * - Files: `attachmentIds` are the canonical chat-file ids (`chat-files-v1`)
 *   the person approved, may be empty and are re-resolved by the host. An
 *   unknown, repeated, unavailable or changed id fails the whole send.
 * - The archive is the existing `nano-web-dialog-transfer-v1` ZIP
 *   (`continuation-copy`), built in a private spool the host deletes on every
 *   outcome. The WebView never receives a token, an address, a path, an
 *   archive or the Web dialog id.
 * - The `Idempotency-Key` is derived by the host from the workspace and the
 *   SHA-256 of the exact archive: the same snapshot sent again is answered
 *   `replayed` and never makes a second dialog; a changed chat is a new one.
 * - The local chat, its history, its runtime and its files are only read. Any
 *   refusal leaves the original unchanged. No agent, Git or project transfer.
 */
export const NANO_WEB_SEND_COMMAND = 'nano_web_send_v1';
/** The archive schema Nano Web and the shipped importer read. */
export const NANO_WEB_SEND_SCHEMA = 'nano-web-dialog-transfer-v1';

export interface NanoWebSendRequestV1 {
  readonly sessionId: string;
  readonly workspaceId: string;
  readonly attachmentIds: readonly string[];
  readonly consent: true;
}

export interface NanoWebSendV1 {
  readonly workspaceName: string;
  /** User and assistant messages Nano Web stored. */
  readonly imported: number;
  readonly skipped: number;
  /** Files in the archive. */
  readonly attachments: number;
  /** The server already had this exact snapshot: no second dialog. */
  readonly replayed: boolean;
}

/**
 * `in-progress` and `busy` are worth retrying; `attachments-not-supported`,
 * `invalid-archive` and `conflict` are final for this snapshot. Every error
 * leaves the local chat and files unchanged.
 */
export type NanoWebSendErrorV1 =
  | 'safe-mode'
  | 'sign-in-required'
  | 'busy'
  | 'consent-required'
  | 'invalid'
  | 'not-found'
  | 'workspace-not-allowed'
  | 'file-unavailable'
  | 'nothing-to-send'
  | 'too-large'
  | 'offline'
  | 'rate-limited'
  | 'credits-exhausted'
  | 'feature-unavailable'
  | 'attachments-not-supported'
  | 'invalid-archive'
  | 'in-progress'
  | 'conflict'
  | 'unavailable';
