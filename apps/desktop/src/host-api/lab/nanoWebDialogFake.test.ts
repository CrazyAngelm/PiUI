import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { NanoWebDialogAcceptedV1, NanoWebDialogOfferV1, NanoWebDialogV1 } from '../../../../../contracts/nano-web-dialog-v1';
import { createNanoWebDialogClient } from '../nanoWebDialogClient';
import { acceptWebDialogOffer, loadWebDialogOffers, openWebDialog } from '../../app/shell/webDialogActions';
import type { ProjectSummary, WorkspaceResult } from './labContracts';
import type { LabHost } from './labHost';
import { LAB_WEB_CONTEXT_IDS, LAB_WEB_DIALOG_CONTEXT, webContextScenarioFromSearch, webDialogScenarioFromSearch } from './nanoWebDialogFake';
import { labHost, rejection } from './labTestKit';

const IMPORT = 'nano_web_dialog_import_v1';

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

function snapshotOfHost(host: LabHost): string {
  return JSON.stringify({
    projects: host.state.projects,
    sessions: [...host.state.sessions.keys()],
  });
}

async function catalog(host: LabHost): Promise<Extract<WorkspaceResult, { type: 'catalog' }>['catalog']> {
  const result = await host.invoke<WorkspaceResult>('workspace_command_v15', { command: { type: 'catalog' } });
  if (result.type !== 'catalog') throw new Error('Expected a catalog.');
  return result.catalog;
}

describe('UI Lab saved Web dialog', () => {
  it('reads the scenario from the URL and defaults to a verified archive', () => {
    expect(webDialogScenarioFromSearch('')).toBe('ready');
    expect(webDialogScenarioFromSearch('?web-dialog=refused')).toBe('refused');
    expect(webDialogScenarioFromSearch('?web-dialog=cancelled')).toBe('cancelled');
    expect(webDialogScenarioFromSearch('?web-dialog=unknown')).toBe('ready');
  });

  it('opens a verified archive as a restricted project that must be trusted before a chat starts', async () => {
    const host = labHost('demo', { nano: 'signed-in' });
    const before = (await catalog(host)).workspaces.length;
    const opened = await host.invoke<NanoWebDialogV1>(IMPORT);
    expect(opened).toEqual({ workspaceId: expect.any(String), messages: 4, attachments: 1, context: LAB_WEB_DIALOG_CONTEXT });
    expect(JSON.stringify(opened)).not.toMatch(/D:\/|sourceSessionId/);
    const workspaces = (await catalog(host)).workspaces;
    expect(workspaces).toHaveLength(before + 1);
    expect(workspaces.find((workspace) => workspace.id === opened.workspaceId)?.trust).toBe('restricted');

    const start = { type: 'createSession', workspaceId: opened.workspaceId, harness: 'nano', permissionMode: 'read-only', model: { id: 'auto', provider: 'nano', name: 'Auto' } };
    expect(await rejection(host.invoke('workspace_command_v15', { command: start }))).toMatchObject({ code: 'NOT_TRUSTED' });
    const sessionsBefore = host.state.sessions.size;

    // The person's own trust decision, through the existing project command.
    const trusted = await host.invoke<ProjectSummary>('set_project_trust', { projectId: opened.workspaceId, trustState: 'trusted' });
    expect(trusted.trustState).toBe('trusted');
    const created = await host.invoke<WorkspaceResult>('workspace_command_v15', { command: start });
    expect(created.type).toBe('session');
    const record = [...host.state.sessions.values()].find((session) => session.workspaceId === opened.workspaceId);
    expect(record).toMatchObject({ harness: 'nano', permissionMode: 'read-only' });
    expect(host.state.sessions.size).toBe(sessionsBefore + 1);
  });

  it('a refused archive changes nothing: no project, no chat, the same catalog', async () => {
    const host = labHost('demo', { nano: 'signed-in', webDialog: 'refused' });
    const before = snapshotOfHost(host);
    const workspaces = (await catalog(host)).workspaces;
    expect(await rejection(host.invoke(IMPORT))).toBe('invalid-archive');
    expect(snapshotOfHost(host)).toBe(before);
    expect((await catalog(host)).workspaces).toEqual(workspaces);
  });

  it('a cancelled chooser changes nothing', async () => {
    const host = labHost('demo', { nano: 'signed-in', webDialog: 'cancelled' });
    const before = snapshotOfHost(host);
    expect(await host.invoke(IMPORT)).toBeNull();
    expect(snapshotOfHost(host)).toBe(before);
  });

  it('a signed-out application and safe mode are refused before any choice, with no account call', async () => {
    for (const nano of ['signed-out', 'expired', 'offline'] as const) {
      const host = labHost('demo', { nano });
      const before = snapshotOfHost(host);
      expect(await rejection(host.invoke(IMPORT)), nano).toBe('sign-in-required');
      expect(snapshotOfHost(host)).toBe(before);
    }
    const safe = labHost('safe', { nano: 'signed-in' });
    expect(safe.state.safeMode).toBe(true);
    expect(await rejection(safe.invoke(IMPORT))).toBe('safe-mode');
  });

  it('reaches the interface as a value: opened, cancelled and refused', async () => {
    const outcomes = [];
    for (const webDialog of ['ready', 'cancelled', 'refused'] as const) {
      const host = labHost('demo', { nano: 'signed-in', webDialog });
      const client = createNanoWebDialogClient((command, args) => host.invoke(command, args));
      outcomes.push(await openWebDialog(() => client.import()));
    }
    expect(outcomes.map((outcome) => outcome.kind)).toEqual(['opened', 'cancelled', 'failed']);
    expect(outcomes[2]).toMatchObject({ code: 'invalid-archive', message: 'This file is not a complete saved Nano Web dialog. Nothing was changed.' });
  });
});

const OFFERS = 'nano_web_dialog_offers_v1';
const ACCEPT = 'nano_web_dialog_accept_v1';

describe('UI Lab incoming Web context', () => {
  it('reads the scenario from the URL and defaults to waiting offers', () => {
    expect(webContextScenarioFromSearch('')).toBe('ready');
    expect(webContextScenarioFromSearch('?web-context=lost-ack')).toBe('lost-ack');
    expect(webContextScenarioFromSearch('?web-context=gone')).toBe('gone');
    expect(webContextScenarioFromSearch('?web-context=unknown')).toBe('ready');
  });

  it('a signed-out application and safe mode are refused before anything is listed or imported', async () => {
    for (const nano of ['signed-out', 'expired', 'offline'] as const) {
      const host = labHost('demo', { nano });
      const before = snapshotOfHost(host);
      expect(await rejection(host.invoke(OFFERS)), nano).toBe('sign-in-required');
      const request = { transferId: LAB_WEB_CONTEXT_IDS.newer, workspaceId: 'any' };
      expect(await rejection(host.invoke(ACCEPT, { request })), nano).toBe('sign-in-required');
      expect(snapshotOfHost(host)).toBe(before);
    }
    const safe = labHost('safe', { nano: 'signed-in' });
    expect(await rejection(safe.invoke(OFFERS))).toBe('safe-mode');
    expect(await rejection(safe.invoke(ACCEPT, { request: { transferId: LAB_WEB_CONTEXT_IDS.newer, workspaceId: 'any' } }))).toBe('safe-mode');
  });

  it('lists only the offers of the selected workspace, newest first, without downloading any', async () => {
    const host = labHost('demo', { nano: 'signed-in' });
    const before = snapshotOfHost(host);
    const offers = await host.invoke<readonly NanoWebDialogOfferV1[]>(OFFERS);
    expect(offers.map((offer) => offer.transferId)).toEqual([LAB_WEB_CONTEXT_IDS.newer, LAB_WEB_CONTEXT_IDS.older]);
    expect(new Set(offers.map((offer) => offer.workspaceId)).size).toBe(1);
    expect(offers.every((offer) => !offer.opened && offer.workspaceName !== '')).toBe(true);
    expect(JSON.stringify(offers)).not.toMatch(/https?:|\/archive|token|D:\//i);
    expect(snapshotOfHost(host)).toBe(before);
    expect(await host.invoke<readonly unknown[]>(OFFERS)).toHaveLength(2);
  });

  it('imports only the offer the person chose, as a restricted project, and drops it from the list', async () => {
    const host = labHost('demo', { nano: 'signed-in' });
    const offers = await host.invoke<readonly NanoWebDialogOfferV1[]>(OFFERS);
    const chosen = offers.find((offer) => offer.transferId === LAB_WEB_CONTEXT_IDS.older);
    if (!chosen) throw new Error('Expected the older offer.');
    const before = (await catalog(host)).workspaces.length;
    const accepted = await host.invoke<NanoWebDialogAcceptedV1>(ACCEPT, { request: { transferId: chosen.transferId, workspaceId: chosen.workspaceId } });
    expect(accepted).toEqual({ workspaceId: expect.any(String), messages: 4, attachments: 1, context: LAB_WEB_DIALOG_CONTEXT, acknowledged: true });
    const workspaces = (await catalog(host)).workspaces;
    expect(workspaces).toHaveLength(before + 1);
    expect(workspaces.find((workspace) => workspace.id === accepted.workspaceId)?.trust).toBe('restricted');
    const start = { type: 'createSession', workspaceId: accepted.workspaceId, harness: 'nano', permissionMode: 'read-only', model: { id: 'auto', provider: 'nano', name: 'Auto' } };
    expect(await rejection(host.invoke('workspace_command_v15', { command: start }))).toMatchObject({ code: 'NOT_TRUSTED' });
    const left = await host.invoke<readonly NanoWebDialogOfferV1[]>(OFFERS);
    expect(left.map((offer) => offer.transferId)).toEqual([LAB_WEB_CONTEXT_IDS.newer]);
  });

  it('refuses an offer of another workspace, a wrong workspace for a real id and an unknown id, and changes nothing', async () => {
    const host = labHost('demo', { nano: 'signed-in' });
    const [first] = await host.invoke<readonly NanoWebDialogOfferV1[]>(OFFERS);
    if (!first) throw new Error('Expected an offer.');
    const before = snapshotOfHost(host);
    for (const request of [
      { transferId: LAB_WEB_CONTEXT_IDS.elsewhere, workspaceId: `${first.workspaceId}-other` },
      { transferId: first.transferId, workspaceId: `${first.workspaceId}-other` },
      { transferId: 'ctr_DAECAwQFBgcICQoLDA0ODw', workspaceId: first.workspaceId },
    ]) {
      expect(await rejection(host.invoke(ACCEPT, { request })), JSON.stringify(request)).toBe('not-found');
    }
    expect(snapshotOfHost(host)).toBe(before);
  });

  it('a lost acknowledgement keeps the copy, repeats only the confirmation and never adds a second project', async () => {
    const host = labHost('demo', { nano: 'signed-in', webContext: 'lost-ack' });
    const client = createNanoWebDialogClient((command, args) => host.invoke(command, args));
    const [chosen] = await client.offers();
    if (!chosen) throw new Error('Expected an offer.');
    const before = (await catalog(host)).workspaces.length;

    const first = await client.accept(chosen);
    expect(first.acknowledged).toBe(false);
    expect((await catalog(host)).workspaces).toHaveLength(before + 1);
    const listed = await client.offers();
    expect(listed.find((offer) => offer.transferId === chosen.transferId)?.opened).toBe(true);

    const second = await client.accept(chosen);
    expect(second.acknowledged).toBe(true);
    expect(second.workspaceId).toBe(first.workspaceId);
    expect((await catalog(host)).workspaces).toHaveLength(before + 1);
    expect((await client.offers()).some((offer) => offer.transferId === chosen.transferId)).toBe(false);
  });

  it('reaches the interface as values: an offer that is gone, a busy dialog and an empty list', async () => {
    for (const [webContext, code] of [['gone', 'not-found'], ['busy', 'dialog-busy']] as const) {
      const host = labHost('demo', { nano: 'signed-in', webContext });
      const client = createNanoWebDialogClient((command, args) => host.invoke(command, args));
      const [chosen] = await client.offers();
      if (!chosen) throw new Error('Expected an offer.');
      const before = snapshotOfHost(host);
      expect(await acceptWebDialogOffer(chosen, (request) => client.accept(request))).toMatchObject({ kind: 'failed', code });
      expect(snapshotOfHost(host)).toBe(before);
    }
    const empty = labHost('demo', { nano: 'signed-in', webContext: 'empty' });
    const client = createNanoWebDialogClient((command, args) => empty.invoke(command, args));
    expect(await loadWebDialogOffers(() => client.offers())).toEqual({ kind: 'listed', offers: [] });
  });
});
