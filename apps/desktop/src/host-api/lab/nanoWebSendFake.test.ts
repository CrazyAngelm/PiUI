import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { NanoWebSendRequestV1 } from '../../../../../contracts/nano-web-send-v1';
import { createNanoWebSendClient, NanoWebSendOperationError } from '../nanoWebSendClient';
import { LAB_CHAT_FILES_SESSION_TITLE } from './chatFilesFake';
import type { ChatFileV1, ChatFilesResult } from './labContracts';
import type { LabHost } from './labHost';
import { labHost } from './labTestKit';
import { LAB_WEB_SEND_SCENARIOS, webSendScenarioFromSearch } from './nanoWebSendFake';

const COMMAND = 'nano_web_send_v1';
const PERSONAL = 'ws_synthetic01';
const TEAM = 'ws_synthetic02';

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

function chatId(host: LabHost): string {
  const session = [...host.state.sessions.values()].find((candidate) => candidate.title === LAB_CHAT_FILES_SESSION_TITLE);
  if (session === undefined) throw new Error('No demo chat');
  return session.id;
}

async function files(host: LabHost, sessionId: string): Promise<ChatFileV1[]> {
  const result = await host.invoke<Extract<ChatFilesResult, { type: 'files' }>>('workspace_chat_files_v1', { command: { type: 'list', sessionId } });
  return result.files;
}

function request(sessionId: string, patch: Partial<NanoWebSendRequestV1> = {}): NanoWebSendRequestV1 {
  return { sessionId, workspaceId: TEAM, attachmentIds: [], consent: true, ...patch };
}

function client(host: LabHost) {
  return createNanoWebSendClient((command, args) => host.invoke(command, args as Record<string, unknown>));
}

async function code(promise: Promise<unknown>): Promise<unknown> {
  const failure = await promise.catch((error: unknown) => error);
  return failure instanceof NanoWebSendOperationError ? failure.code : failure;
}

/** What a refusal must not touch: the chat, its blocks and its files. */
function snapshot(host: LabHost, sessionId: string): string {
  const record = host.state.sessions.get(sessionId);
  return JSON.stringify({ blocks: record?.blocks, revision: record?.revision, sessions: [...host.state.sessions.keys()], projects: host.state.projects });
}

describe('UI Lab Continue in Nano Web', () => {
  it('reads the scenario from the URL and defaults to a plain send', () => {
    expect(webSendScenarioFromSearch('')).toBe('ready');
    for (const name of LAB_WEB_SEND_SCENARIOS) expect(webSendScenarioFromSearch(`?web-send=${name}`)).toBe(name);
    expect(webSendScenarioFromSearch('?web-send=unknown')).toBe('ready');
  });

  it('sends the chat to the chosen workspace and repeats the same snapshot as a replay', async () => {
    const host = labHost('demo', { nano: 'signed-in' });
    const id = chatId(host);
    const ids = (await files(host, id)).filter((file) => file.unavailable !== true).slice(0, 2).map((file) => file.id);
    expect(ids).toHaveLength(2);
    const before = snapshot(host, id);
    const first = await client(host).send(request(id, { attachmentIds: ids }));
    expect(first).toMatchObject({ workspaceName: 'Team', attachments: 2, skipped: 0, replayed: false });
    expect(first.imported).toBeGreaterThan(0);
    const again = await client(host).send(request(id, { attachmentIds: ids }));
    expect(again).toEqual({ ...first, replayed: true });
    // Another workspace, or another file set, is another snapshot.
    expect((await client(host).send(request(id, { attachmentIds: ids, workspaceId: PERSONAL }))).replayed).toBe(false);
    expect((await client(host).send(request(id))).replayed).toBe(false);
    expect(snapshot(host, id), 'the local chat is only read').toBe(before);
    expect(JSON.stringify(first)).not.toMatch(/ws_|hs_|D:\/|sessionId|path/);
  });

  it('refuses without consent, outside the account workspaces, and for unknown chats or files, leaving everything as it was', async () => {
    const host = labHost('demo', { nano: 'signed-in' });
    const id = chatId(host);
    const [first] = await files(host, id);
    const before = snapshot(host, id);
    const raw = (patch: Record<string, unknown>) => host.invoke(COMMAND, { request: { ...request(id), ...patch } });

    expect(await host.invoke(COMMAND, { request: { ...request(id), consent: false } }).catch((error: unknown) => error)).toBe('consent-required');
    expect(await raw({ consent: undefined }).catch((error: unknown) => error)).toBe('consent-required');
    for (const workspaceId of ['', 'ws_elsewhere', 'ws_synthetic0', undefined]) {
      expect(await raw({ workspaceId }).catch((error: unknown) => error), String(workspaceId)).toBe('workspace-not-allowed');
    }
    expect(await raw({ sessionId: 'not-a-uuid' }).catch((error: unknown) => error)).toBe('invalid');
    expect(await raw({ sessionId: '00000000-0000-4000-8000-000000000000' }).catch((error: unknown) => error)).toBe('not-found');
    expect(await raw({ attachmentIds: ['not-a-uuid'] }).catch((error: unknown) => error)).toBe('invalid');
    expect(await raw({ attachmentIds: [first?.id, first?.id] }).catch((error: unknown) => error)).toBe('invalid');
    expect(await raw({ attachmentIds: 'x' }).catch((error: unknown) => error)).toBe('invalid');
    expect(await raw({ attachmentIds: ['22222222-2222-4222-8222-222222222222'] }).catch((error: unknown) => error)).toBe('file-unavailable');
    // One unknown id fails the whole send, even beside a good one.
    expect(await raw({ attachmentIds: [first?.id, '22222222-2222-4222-8222-222222222222'] }).catch((error: unknown) => error)).toBe('file-unavailable');
    expect(snapshot(host, id)).toBe(before);
  });

  it('is refused in safe mode and signed out, before any chat is looked at', async () => {
    const signedOut = labHost('demo', { nano: 'signed-out' });
    expect(await code(client(signedOut).send(request(chatId(signedOut))))).toBe('sign-in-required');
    const safe = labHost('demo', { nano: 'signed-in' });
    safe.state.safeMode = true;
    expect(await code(client(safe).send(request('not-a-uuid')))).toBe('safe-mode');
  });

  it('shows the current server limits: files are refused, the chat alone goes', async () => {
    const host = labHost('demo', { nano: 'signed-in', webSend: 'attachments-refused' });
    const id = chatId(host);
    const [file] = await files(host, id);
    const before = snapshot(host, id);
    expect(await code(client(host).send(request(id, { attachmentIds: [file?.id ?? ''] })))).toBe('attachments-not-supported');
    expect(snapshot(host, id), 'the original is preserved').toBe(before);
    await expect(client(host).send(request(id))).resolves.toMatchObject({ attachments: 0, replayed: false });
  });

  it('keeps the chat when the server is busy or Nano is unreachable', async () => {
    const busy = labHost('demo', { nano: 'signed-in', webSend: 'in-progress' });
    const id = chatId(busy);
    const before = snapshot(busy, id);
    expect(await code(client(busy).send(request(id)))).toBe('in-progress');
    await expect(client(busy).send(request(id))).resolves.toMatchObject({ replayed: false });
    expect(snapshot(busy, id)).toBe(before);

    const offline = labHost('demo', { nano: 'signed-in', webSend: 'offline' });
    const offlineId = chatId(offline);
    const offlineBefore = snapshot(offline, offlineId);
    expect(await code(client(offline).send(request(offlineId)))).toBe('offline');
    expect(snapshot(offline, offlineId)).toBe(offlineBefore);
  });

  it('refuses a chat that has no complete message to send', async () => {
    const host = labHost('demo', { nano: 'signed-in' });
    const id = chatId(host);
    const record = host.state.sessions.get(id);
    if (record === undefined) throw new Error('No demo chat');
    record.blocks = record.blocks.filter((block) => block.kind !== 'user' && block.kind !== 'assistant');
    expect(await code(client(host).send(request(id)))).toBe('nothing-to-send');
  });
});
