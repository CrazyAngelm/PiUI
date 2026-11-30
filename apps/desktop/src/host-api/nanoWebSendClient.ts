import {
  NANO_WEB_SEND_COMMAND,
  type NanoWebSendErrorV1,
  type NanoWebSendRequestV1,
  type NanoWebSendV1,
} from '../../../../contracts/nano-web-send-v1';
import { hostInvoke, type HostInvoke } from './transport';

/** Every failure leaves the local chat, its history and its files exactly as they were. */
export const NANO_WEB_SEND_ERROR_COPY: Readonly<Record<NanoWebSendErrorV1, string>> = {
  'safe-mode': 'Safe mode is on, so this chat cannot be sent to Nano Web. Nothing was changed.',
  'sign-in-required': 'Sign in to Nano to continue this chat in Nano Web. Nothing was changed.',
  busy: 'Another chat is being sent to Nano Web. Nothing was changed.',
  'consent-required': 'Confirm that you want to send this chat and the selected files. Nothing was changed.',
  invalid: 'This chat or one of its files cannot be sent. Nothing was changed.',
  'not-found': 'This chat was not found on this computer. Nothing was changed.',
  'workspace-not-allowed': 'Choose one of your Nano workspaces. Nothing was changed.',
  'file-unavailable': 'A selected file is no longer available or changed while it was read. Nothing was changed.',
  'nothing-to-send': 'This chat has no complete messages to send yet. Nothing was changed.',
  'too-large': 'This chat with its files is larger than Nano Web accepts. Nothing was changed.',
  offline: 'Nano could not be reached. Nothing was changed.',
  'rate-limited': 'Too many requests to Nano. Try again in a moment. Nothing was changed.',
  'credits-exhausted': 'This workspace cannot take new dialogs right now. Nothing was changed.',
  'feature-unavailable': 'Nano Web does not accept chats from this computer for this workspace. Nothing was changed.',
  'attachments-not-supported': 'Nano Web cannot take files with a dialog yet. Send the chat without files. Nothing was changed.',
  'invalid-archive': 'Nano Web did not accept this chat. Nothing was changed.',
  'in-progress': 'This chat is still being received by Nano Web. Try again in a moment. Nothing was changed.',
  conflict: 'Nano Web already holds a different chat for this send. Try again. Nothing was changed.',
  unavailable: 'The chat could not be sent to Nano Web. Nothing was changed.',
};

const KNOWN = new Set<string>(Object.keys(NANO_WEB_SEND_ERROR_COPY));

/** A host answer outside the contract is `unavailable`. */
export function nanoWebSendError(failure: unknown): NanoWebSendErrorV1 {
  return typeof failure === 'string' && KNOWN.has(failure) ? (failure as NanoWebSendErrorV1) : 'unavailable';
}

/** A typed failure; its message is the English copy the interface translates. */
export class NanoWebSendOperationError extends Error {
  readonly code: NanoWebSendErrorV1;

  constructor(code: NanoWebSendErrorV1) {
    super(NANO_WEB_SEND_ERROR_COPY[code]);
    this.name = 'NanoWebSendOperationError';
    this.code = code;
  }
}

const count = (value: unknown): value is number => typeof value === 'number' && Number.isSafeInteger(value) && value >= 0;

/** The host's answer is checked like any IPC value: `undefined` is a malformed one. */
export function decodeNanoWebSend(value: unknown): NanoWebSendV1 | undefined {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return undefined;
  const { workspaceName, imported, skipped, attachments, replayed } = value as Record<string, unknown>;
  if (typeof workspaceName !== 'string' || !count(imported) || imported < 1 || !count(skipped) || !count(attachments) || typeof replayed !== 'boolean') {
    return undefined;
  }
  return { workspaceName, imported, skipped, attachments, replayed };
}

export interface NanoWebSendClient {
  /**
   * Sends a copy of the chat to the chosen workspace. Refuses a request without
   * the person's consent before it reaches the host.
   */
  send(request: NanoWebSendRequestV1): Promise<NanoWebSendV1>;
}

/** The invoke seam lets the UI Lab host answer in tests, as for the other Nano clients. */
export function createNanoWebSendClient(invoke: HostInvoke): NanoWebSendClient {
  return {
    async send(request) {
      // The type says `true`; a caller outside the type system must not slip past it.
      if ((request.consent as unknown) !== true) throw new NanoWebSendOperationError('consent-required');
      let answer: unknown;
      try {
        answer = await invoke<unknown>(NANO_WEB_SEND_COMMAND, {
          request: {
            sessionId: request.sessionId,
            workspaceId: request.workspaceId,
            attachmentIds: [...request.attachmentIds],
            consent: true,
          },
        });
      } catch (failure) {
        throw new NanoWebSendOperationError(nanoWebSendError(failure));
      }
      const decoded = decodeNanoWebSend(answer);
      if (decoded === undefined) throw new NanoWebSendOperationError('unavailable');
      return decoded;
    },
  };
}

export const nanoWebSend: NanoWebSendClient = createNanoWebSendClient(hostInvoke);
