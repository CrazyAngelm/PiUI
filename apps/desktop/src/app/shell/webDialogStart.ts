import type {
  NanoWebDialogV1,
} from '../../../../../contracts/nano-web-dialog-v1';
import type { HarnessKind, PermissionMode } from '../../../../../contracts/workspace-v15';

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

/** The moment an offer was made, for the list; an unreadable stamp is shown as it is. */
export function webDialogOfferTime(createdAt: string, locale: string | undefined = undefined): string {
  const at = new Date(createdAt);
  return Number.isNaN(at.getTime()) ? createdAt : at.toLocaleString(locale, { dateStyle: 'medium', timeStyle: 'short' });
}
