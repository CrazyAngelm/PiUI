import type { NanoWebSendErrorV1, NanoWebSendRequestV1, NanoWebSendV1 } from '../../../../../contracts/nano-web-send-v1';
import type { LabHandlers } from './labHandlers';
import { isUuid } from './labRandom';
import type { LabState } from './labState';
import type { LabNanoAccount } from './nanoAccountFake';

/**
 * "Continue in Nano Web" (`nano_web_send_v1`). The Lab has no server, so the
 * scenario decides what the host would meet, with the host's own rules applied
 * first (consent, safe mode, sign-in, the account's workspaces, the chat, the
 * approved file ids):
 * - `ready`: the chat is sent; sending the same snapshot again (same chat,
 *   workspace, files and messages) answers `replayed` and makes no second dialog;
 * - `attachments-refused`: Nano Web cannot take files with a dialog yet, as the
 *   server answers today: a send with files is `attachments-not-supported`, a
 *   send without files works;
 * - `in-progress`: the first attempt is still running on the server
 *   (`in-progress`); the next one with the same snapshot succeeds;
 * - `offline`: Nano cannot be reached.
 * Every refusal leaves the lab chat and its files untouched, and the Lab never
 * makes a network request. Each accepted send is recorded on
 * `window.__piuiLabNanoWebSends` (no ids of files, no text) for the e2e specs.
 */
export const LAB_WEB_SEND_SCENARIOS = ['ready', 'attachments-refused', 'in-progress', 'offline'] as const;
export type LabWebSendScenario = (typeof LAB_WEB_SEND_SCENARIOS)[number];

/** `?web-send=attachments-refused`. */
export function webSendScenarioFromSearch(search: string): LabWebSendScenario {
  const requested = new URLSearchParams(search).get('web-send');
  return LAB_WEB_SEND_SCENARIOS.find((name) => name === requested) ?? 'ready';
}

export interface LabWebSendRecord {
  readonly workspaceId: string;
  readonly attachments: number;
  readonly replayed: boolean;
}

declare global {
  interface Window {
    __piuiLabNanoWebSends?: LabWebSendRecord[];
  }
}

export function createLabNanoWebSend(
  state: LabState,
  account: LabNanoAccount,
  scenario: LabWebSendScenario,
  /** The chat file ids the host's registry knows for a session (`workspace_chat_files_v1` list). */
  knownFiles: (sessionId: string) => Promise<readonly string[]>,
): LabHandlers {
  const records: LabWebSendRecord[] = [];
  if (typeof window !== 'undefined') window.__piuiLabNanoWebSends = records;
  /** Snapshots the "server" already holds: the idempotency key of the host. */
  const held = new Set<string>();
  let running = scenario === 'in-progress';

  function fail(code: NanoWebSendErrorV1): never {
    throw code;
  }

  return {
    nano_web_send_v1: async (args): Promise<NanoWebSendV1> => {
      const { request } = (args ?? {}) as { request?: Partial<NanoWebSendRequestV1> };
      // Like the host: consent first, then safe mode and sign-in, then the ids.
      if (request?.consent !== true) fail('consent-required');
      if (state.safeMode) fail('safe-mode');
      const status = account.status();
      if (status.state !== 'signed-in') fail('sign-in-required');
      const workspace = status.workspaces.find((item) => item.id === request.workspaceId);
      if (workspace === undefined) fail('workspace-not-allowed');

      const { sessionId, attachmentIds } = request;
      if (typeof sessionId !== 'string' || !isUuid(sessionId)) fail('invalid');
      if (!Array.isArray(attachmentIds) || attachmentIds.some((id) => typeof id !== 'string')) fail('invalid');
      const record = state.sessions.get(sessionId);
      if (record === undefined) fail('not-found');
      const ids = attachmentIds as readonly string[];
      if (ids.some((id) => !isUuid(id)) || new Set(ids).size !== ids.length) fail('invalid');
      if (ids.length > 0) {
        const known = new Set(await knownFiles(sessionId));
        // An id the registry never handed out for this chat fails the whole send.
        if (ids.some((id) => !known.has(id))) fail('file-unavailable');
      }
      const messages = record.blocks.filter(
        (block) => (block.kind === 'user' || block.kind === 'assistant') && block.status === 'complete' && (block.text ?? '').trim() !== '',
      ).length;
      if (messages === 0) fail('nothing-to-send');

      if (scenario === 'offline') fail('offline');
      if (scenario === 'attachments-refused' && ids.length > 0) fail('attachments-not-supported');
      if (running) {
        running = false;
        fail('in-progress');
      }
      const snapshot = JSON.stringify([sessionId, workspace.id, ids, messages]);
      const replayed = held.has(snapshot);
      held.add(snapshot);
      records.push({ workspaceId: workspace.id, attachments: ids.length, replayed });
      return { workspaceName: workspace.name, imported: messages, skipped: 0, attachments: ids.length, replayed };
    },
  };
}
