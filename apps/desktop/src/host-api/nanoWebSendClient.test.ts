import { describe, expect, it, vi } from 'vitest';
import { NANO_WEB_SEND_COMMAND, type NanoWebSendErrorV1, type NanoWebSendRequestV1 } from '../../../../contracts/nano-web-send-v1';
import {
  NANO_WEB_SEND_ERROR_COPY,
  NanoWebSendOperationError,
  createNanoWebSendClient,
  decodeNanoWebSend,
  nanoWebSendError,
} from './nanoWebSendClient';

const REQUEST: NanoWebSendRequestV1 = {
  sessionId: '7f9d6b3e-8f6a-4c3a-9d5e-3f2c1a0b9e8d',
  workspaceId: 'ws_synthetic02',
  attachmentIds: ['11111111-1111-4111-8111-111111111111'],
  consent: true,
};

const SENT = { workspaceName: 'Team', imported: 4, skipped: 1, attachments: 1, replayed: false };

const ALL_ERRORS: readonly NanoWebSendErrorV1[] = [
  'safe-mode', 'sign-in-required', 'busy', 'consent-required', 'invalid', 'not-found', 'workspace-not-allowed',
  'file-unavailable', 'nothing-to-send', 'too-large', 'offline', 'rate-limited', 'credits-exhausted',
  'feature-unavailable', 'attachments-not-supported', 'invalid-archive', 'in-progress', 'conflict', 'unavailable',
];

describe('Nano Web send client', () => {
  it('sends exactly the request fields the host accepts and returns the checked answer', async () => {
    const invoke = vi.fn().mockResolvedValue(SENT);
    const client = createNanoWebSendClient(invoke);
    await expect(client.send(REQUEST)).resolves.toEqual(SENT);
    expect(invoke).toHaveBeenCalledOnce();
    expect(invoke).toHaveBeenCalledWith(NANO_WEB_SEND_COMMAND, {
      request: { sessionId: REQUEST.sessionId, workspaceId: REQUEST.workspaceId, attachmentIds: [...REQUEST.attachmentIds], consent: true },
    });
  });

  it('never sends a request without the explicit consent, and never invents a workspace', async () => {
    const invoke = vi.fn().mockResolvedValue(SENT);
    const client = createNanoWebSendClient(invoke);
    for (const consent of [false, undefined, null, 1, 'true']) {
      const refused = await client.send({ ...REQUEST, consent } as unknown as NanoWebSendRequestV1).catch((failure: unknown) => failure);
      expect(refused).toBeInstanceOf(NanoWebSendOperationError);
      expect((refused as NanoWebSendOperationError).code).toBe('consent-required');
    }
    expect(invoke).not.toHaveBeenCalled();
    // The workspace is the caller's; the client adds no default, path or token.
    await client.send({ ...REQUEST, attachmentIds: [] });
    const [, args] = invoke.mock.calls[0] as [string, { request: Record<string, unknown> }];
    expect(Object.keys(args.request).sort()).toEqual(['attachmentIds', 'consent', 'sessionId', 'workspaceId']);
    expect(args.request.workspaceId).toBe(REQUEST.workspaceId);
  });

  it('maps every host refusal to its typed error and anything else to unavailable', async () => {
    for (const code of ALL_ERRORS) {
      const client = createNanoWebSendClient(vi.fn().mockRejectedValue(code));
      const refused = await client.send(REQUEST).catch((failure: unknown) => failure);
      expect(refused).toBeInstanceOf(NanoWebSendOperationError);
      expect((refused as NanoWebSendOperationError).code).toBe(code);
      expect((refused as Error).message).toBe(NANO_WEB_SEND_ERROR_COPY[code]);
    }
    for (const strange of ['teapot', undefined, null, 5, { code: 'invalid' }, new Error('invalid')]) {
      expect(nanoWebSendError(strange)).toBe('unavailable');
    }
  });

  it('says in every refusal that nothing was changed', () => {
    expect(Object.keys(NANO_WEB_SEND_ERROR_COPY).sort()).toEqual([...ALL_ERRORS].sort());
    for (const [code, copy] of Object.entries(NANO_WEB_SEND_ERROR_COPY)) {
      expect(copy, code).toMatch(/Nothing was changed\.$/);
    }
  });

  it('refuses an answer outside the contract', async () => {
    for (const answer of [
      null, undefined, [], 'sent', { ...SENT, workspaceName: 5 }, { ...SENT, imported: 0 }, { ...SENT, imported: 1.5 },
      { ...SENT, skipped: -1 }, { ...SENT, attachments: '1' }, { ...SENT, replayed: 'no' }, { workspaceName: 'Team' },
    ]) {
      const client = createNanoWebSendClient(vi.fn().mockResolvedValue(answer));
      const refused = await client.send(REQUEST).catch((failure: unknown) => failure);
      expect((refused as NanoWebSendOperationError).code, JSON.stringify(answer)).toBe('unavailable');
    }
    // Extra host fields are dropped, not passed on.
    expect(decodeNanoWebSend({ ...SENT, sessionId: 'hs_1', path: 'C:/x' })).toEqual(SENT);
  });
});
