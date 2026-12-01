import { describe, expect, it, vi } from 'vitest';
import type { NanoWebDialogOfferV1, NanoWebDialogV1 } from '../../../../../contracts/nano-web-dialog-v1';
import {
  NANO_WEB_DIALOG_ERROR_COPY,
  NANO_WEB_DIALOG_TRANSFER_ERROR_COPY,
  NanoWebDialogOperationError,
  decodeNanoWebDialog,
  decodeNanoWebDialogAccepted,
  decodeNanoWebDialogOffers,
} from '../../host-api/nanoWebDialogClient';
import { translate } from '../../features/locale/language';
import {
  WEB_DIALOG_SELECTION,
  firstWebDialogRequest,
  webDialogApplies,
  webDialogOfferTime,
  webDialogOffered,
} from './webDialogStart';
import { acceptWebDialogOffer, loadWebDialogOffers, openWebDialog } from './webDialogActions';

const dialog: NanoWebDialogV1 = {
  workspaceId: 'project-1',
  messages: 4,
  attachments: 1,
  context: '[Saved Nano Web dialog]\n…\n[End of saved Nano Web dialog]',
};
const ready = { remote: false, safeMode: false, signedIn: true, nanoAvailable: true };

describe('the saved Web dialog entry', () => {
  it('is offered only where the whole path can work', () => {
    expect(webDialogOffered(ready)).toBe(true);
    for (const blocked of [{ remote: true }, { safeMode: true }, { signedIn: false }, { nanoAvailable: false }]) {
      expect(webDialogOffered({ ...ready, ...blocked }), JSON.stringify(blocked)).toBe(false);
    }
  });

  it('asks for a plain read-only Nano chat and never names a model', () => {
    expect(WEB_DIALOG_SELECTION).toEqual({ harness: 'nano', permissionMode: 'read-only' });
  });

  it('sends the host reference block and the person’s own words, in that order and nothing else', () => {
    expect(firstWebDialogRequest(dialog, 'Summarize the open points')).toBe(`${dialog.context}\n\nSummarize the open points`);
  });

  it('applies only to its own project and a direct Nano chat', () => {
    const picks = { workspaceId: 'project-1', harness: 'nano' as const, indirect: false };
    expect(webDialogApplies(dialog, picks)).toBe(true);
    expect(webDialogApplies(undefined, picks)).toBe(false);
    expect(webDialogApplies(dialog, { ...picks, workspaceId: 'project-2' })).toBe(false);
    expect(webDialogApplies(dialog, { ...picks, harness: 'codex' })).toBe(false);
    expect(webDialogApplies(dialog, { ...picks, harness: '' })).toBe(false);
    expect(webDialogApplies(dialog, { ...picks, indirect: true })).toBe(false);
  });
});

describe('opening a saved Web dialog', () => {
  it('reports the opened project and keeps a cancelled chooser a no-op', async () => {
    expect(await openWebDialog(async () => dialog)).toEqual({ kind: 'opened', dialog });
    expect(await openWebDialog(async () => null)).toEqual({ kind: 'cancelled' });
  });

  it('turns every failure into a value with its translated copy, so nothing else changes', async () => {
    for (const code of ['safe-mode', 'sign-in-required', 'busy', 'invalid-archive', 'unavailable'] as const) {
      const outcome = await openWebDialog(async () => { throw new NanoWebDialogOperationError(code); });
      expect(outcome).toEqual({ kind: 'failed', code, message: NANO_WEB_DIALOG_ERROR_COPY[code] });
      expect(translate(NANO_WEB_DIALOG_ERROR_COPY[code], 'ru'), code).not.toBe(NANO_WEB_DIALOG_ERROR_COPY[code]);
    }
    const unknown = await openWebDialog(vi.fn(async () => { throw new Error('boom'); }));
    expect(unknown).toMatchObject({ kind: 'failed', code: 'unavailable' });
  });
});

describe('the host answer', () => {
  it('is checked before the interface trusts it', () => {
    expect(decodeNanoWebDialog(null)).toBeNull();
    expect(decodeNanoWebDialog(dialog)).toEqual(dialog);
    for (const bad of [undefined, 'x', [], {}, { ...dialog, workspaceId: '' }, { ...dialog, context: '' }, { ...dialog, messages: 0 },
      { ...dialog, messages: 1.5 }, { ...dialog, attachments: -1 }, { ...dialog, messages: '4' }]) {
      expect(decodeNanoWebDialog(bad), JSON.stringify(bad)).toBeUndefined();
    }
  });

  it('keeps only the four contract fields', () => {
    expect(Object.keys(decodeNanoWebDialog({ ...dialog, path: 'C:/secret', sourceSessionId: 'x' }) ?? {}).sort())
      .toEqual(['attachments', 'context', 'messages', 'workspaceId']);
  });
});

const offer: NanoWebDialogOfferV1 = {
  transferId: 'ctr_AAECAwQFBgcICQoLDA0ODw',
  workspaceId: 'ws-team',
  workspaceName: 'Team',
  createdAt: '2026-11-28T10:00:00Z',
  expiresAt: '2099-01-01T00:00:00Z',
  opened: false,
};

describe('incoming Web context offers', () => {
  it('lists what waits for this computer and turns a failure into a value with its translated copy', async () => {
    expect(await loadWebDialogOffers(async () => [offer])).toEqual({ kind: 'listed', offers: [offer] });
    for (const code of ['safe-mode', 'sign-in-required', 'offline', 'dialog-busy'] as const) {
      const outcome = await loadWebDialogOffers(async () => { throw new NanoWebDialogOperationError(code); });
      expect(outcome).toEqual({ kind: 'failed', code, message: NANO_WEB_DIALOG_TRANSFER_ERROR_COPY[code] });
    }
    expect(await loadWebDialogOffers(async () => { throw new Error('boom'); })).toMatchObject({ kind: 'failed', code: 'unavailable' });
  });

  it('asks the host for exactly the chosen offer, by transfer id and workspace, and nothing else', async () => {
    const accept = vi.fn(async (_request: { readonly transferId: string; readonly workspaceId: string }) => ({ ...dialog, acknowledged: true }));
    const alreadyOpened: NanoWebDialogOfferV1 = { ...offer, opened: true };
    const outcome = await acceptWebDialogOffer(alreadyOpened, accept);
    expect(accept).toHaveBeenCalledTimes(1);
    expect(accept).toHaveBeenCalledWith({ transferId: offer.transferId, workspaceId: offer.workspaceId });
    expect(outcome).toEqual({ kind: 'opened', dialog, acknowledged: true });
  });

  it('keeps a saved context usable when the server has not been told, and reports that honestly', async () => {
    const outcome = await acceptWebDialogOffer(offer, async () => ({ ...dialog, acknowledged: false }));
    expect(outcome).toEqual({ kind: 'opened', dialog, acknowledged: false });
  });

  it('turns a refused choice into a value that names the reason and changes nothing', async () => {
    for (const code of ['not-found', 'dialog-busy', 'empty-dialog', 'too-large', 'invalid-archive'] as const) {
      const outcome = await acceptWebDialogOffer(offer, async () => { throw new NanoWebDialogOperationError(code); });
      expect(outcome).toEqual({ kind: 'failed', code, message: NANO_WEB_DIALOG_TRANSFER_ERROR_COPY[code] });
      expect(translate(NANO_WEB_DIALOG_TRANSFER_ERROR_COPY[code], 'ru'), code).not.toBe(NANO_WEB_DIALOG_TRANSFER_ERROR_COPY[code]);
    }
  });

  it('shares the saved-archive selection: a read-only Nano chat that is never raised', () => {
    expect(WEB_DIALOG_SELECTION.permissionMode).toBe('read-only');
    expect(NANO_WEB_DIALOG_TRANSFER_ERROR_COPY['sign-in-required']).toBe(NANO_WEB_DIALOG_ERROR_COPY['sign-in-required']);
  });

  it('shows the offer time, and an unreadable stamp as it is', () => {
    expect(webDialogOfferTime('not a time')).toBe('not a time');
    expect(webDialogOfferTime('2026-11-28T10:00:00Z', 'en')).toMatch(/2026/);
  });
});

describe('the incoming context host answers', () => {
  it('accepts only well-formed offers and refuses the whole list for one bad one', () => {
    expect(decodeNanoWebDialogOffers([offer])).toEqual([offer]);
    expect(decodeNanoWebDialogOffers([])).toEqual([]);
    for (const bad of [undefined, 'x', {}, [null], [{ ...offer, transferId: 'ctr_short' }], [{ ...offer, transferId: 'abc_AAECAwQFBgcICQoLDA0ODw' }],
      [{ ...offer, workspaceId: '' }], [{ ...offer, opened: 'no' }], [offer, { ...offer, createdAt: '' }]]) {
      expect(decodeNanoWebDialogOffers(bad), JSON.stringify(bad)).toBeUndefined();
    }
  });

  it('keeps only the contract fields of an offer', () => {
    const [decoded] = decodeNanoWebDialogOffers([{ ...offer, archiveUrl: 'https://example.invalid/a.zip', token: 'secret' }]) ?? [];
    expect(Object.keys(decoded ?? {}).sort()).toEqual(['createdAt', 'expiresAt', 'opened', 'transferId', 'workspaceId', 'workspaceName']);
  });

  it('needs the acknowledgement flag next to the dialog', () => {
    expect(decodeNanoWebDialogAccepted({ ...dialog, acknowledged: false })).toEqual({ ...dialog, acknowledged: false });
    expect(decodeNanoWebDialogAccepted(dialog)).toBeUndefined();
    expect(decodeNanoWebDialogAccepted({ ...dialog, acknowledged: 'yes' })).toBeUndefined();
    expect(decodeNanoWebDialogAccepted(null)).toBeUndefined();
  });
});
