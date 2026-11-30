// Execution-host relay of the synthetic dev server (ADR-080): the discovery,
// enrollment, SSE stream and frames POST of `/api/desktop/v1/hosts*`, checked
// against `contracts/fixtures/unified-shell/nano-hosts-v1.json` and the rules
// of `NanoDesktopHostRelay`. Synthetic evidence only: this proves the dev
// server's relay, not a transfer between two real Desktops.
//
//   node --test tools/nano-dev-server/hosts.test.mjs

import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import { after, describe, it } from 'node:test';

import { startNanoDevServer } from './server.mjs';

const API = '/api/desktop/v1';
const CLIENT = 'nano-desktop/0.3.0';
const REDIRECT = 'http://127.0.0.1:53211/callback';
const FIXTURE = JSON.parse(fs.readFileSync(new URL('../../contracts/fixtures/unified-shell/nano-hosts-v1.json', import.meta.url), 'utf8'));
/** The scope string the Desktop requests for an execution host (`EXECUTION_HOST_SCOPE` of piui-nano). */
const BOTH = 'openid profile offline_access nano.desktop nano.desktop.host nano.desktop.control';
const HOST_ONLY = 'openid profile offline_access nano.desktop nano.desktop.host';
const CONTROL_ONLY = 'openid profile offline_access nano.desktop nano.desktop.control';
const NO_ROLE = 'openid profile offline_access nano.desktop';

const servers = [];
const streams = [];

async function start(options = {}) {
  const server = await startNanoDevServer({ port: 0, executionHosts: true, ...options });
  servers.push(server);
  return server;
}

after(async () => {
  for (const stream of streams) stream.close();
  await Promise.all(servers.map((server) => server.close()));
});

const base64url = (bytes) => Buffer.from(bytes).toString('base64url');
const grantId = () => `hgr_${base64url(crypto.randomBytes(16))}`;
const spki = () => base64url(crypto.generateKeyPairSync('ed25519').publicKey.export({ type: 'spki', format: 'der' }));
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function signIn(server, scope, extra = {}) {
  const verifier = crypto.randomBytes(32).toString('base64url');
  const challenge = crypto.createHash('sha256').update(verifier).digest('base64url');
  const url = new URL('/connect/authorize', server.origin);
  const query = { client_id: 'nano-desktop', response_type: 'code', redirect_uri: REDIRECT, scope, state: 's', code_challenge: challenge, code_challenge_method: 'S256', device_name: 'Test', ...extra };
  for (const [key, value] of Object.entries(query)) url.searchParams.set(key, value);
  const page = await fetch(url, { redirect: 'manual' });
  if (page.status === 302) return { refused: new URL(page.headers.get('location')).searchParams.get('error') };
  const txn = /name="txn" value="([^"]+)"/.exec(await page.text())[1];
  const decision = await fetch(new URL('/connect/authorize', server.origin), {
    method: 'POST',
    redirect: 'manual',
    headers: { 'content-type': 'application/x-www-form-urlencoded' },
    body: new URLSearchParams({ txn, decision: 'approve' }),
  });
  const code = new URL(decision.headers.get('location')).searchParams.get('code');
  const response = await fetch(new URL('/connect/token', server.origin), {
    method: 'POST',
    headers: { 'content-type': 'application/x-www-form-urlencoded' },
    body: new URLSearchParams({ client_id: 'nano-desktop', grant_type: 'authorization_code', code, redirect_uri: REDIRECT, code_verifier: verifier }),
  });
  assert.equal(response.status, 200);
  const tokens = await response.json();
  const me = await (await call(server, tokens.access_token, 'GET', '/me')).json();
  return { token: tokens.access_token, refresh: tokens.refresh_token, scope: tokens.scope, id: me.device.id, user: me.user.id };
}

function call(server, token, method, path, body = undefined, headers = {}) {
  return fetch(new URL(`${API}${path}`, server.origin), {
    method,
    headers: {
      ...(token ? { authorization: `Bearer ${token}` } : {}),
      'x-nano-client': CLIENT,
      ...(body === undefined ? {} : { 'content-type': 'application/json' }),
      ...headers,
    },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
}

/** `{ status, body }` of a JSON (or empty) answer. */
async function json(server, token, method, path, body = undefined) {
  const response = await call(server, token, method, path, body);
  const text = await response.text();
  return { status: response.status, body: text ? JSON.parse(text) : null };
}

/** A Server-Sent Events reader: events in order, comments counted, the end observable. */
async function openStream(server, token) {
  const abort = new AbortController();
  const response = await fetch(new URL(`${API}/hosts/stream`, server.origin), {
    headers: { authorization: `Bearer ${token}`, 'x-nano-client': CLIENT, accept: 'text/event-stream' },
    signal: abort.signal,
  });
  const stream = { response, status: response.status, events: [], comments: 0, ended: false, waiting: null, close: () => abort.abort() };
  streams.push(stream);
  if (response.status !== 200) {
    stream.error = await response.json();
    return stream;
  }
  stream.done = (async () => {
    const decoder = new TextDecoder();
    let buffer = '';
    try {
      for await (const chunk of response.body) {
        buffer += decoder.decode(chunk, { stream: true });
        let end;
        while ((end = buffer.indexOf('\n\n')) >= 0) {
          const block = buffer.slice(0, end);
          buffer = buffer.slice(end + 2);
          if (block.startsWith(':')) stream.comments += 1;
          else stream.events.push(JSON.parse(block.replace(/^data: /, '')));
          stream.waiting?.();
        }
      }
    } catch {
      // aborted or reset
    }
    stream.ended = true;
    stream.waiting?.();
  })();
  stream.next = async (ms = 2000) => {
    const deadline = Date.now() + ms;
    while (stream.events.length === 0) {
      if (stream.ended) throw new Error('the stream ended');
      const left = deadline - Date.now();
      if (left <= 0) throw new Error('no event in time');
      await new Promise((resolve) => {
        stream.waiting = resolve;
        setTimeout(resolve, left);
      });
    }
    return stream.events.shift();
  };
  stream.quiet = async (ms = 150) => {
    await sleep(ms);
    assert.deepEqual(stream.events, [], 'no event expected');
  };
  stream.end = async (ms = 3000) => {
    await Promise.race([stream.done, sleep(ms)]);
    assert.equal(stream.ended, true, 'the stream should have ended');
  };
  return stream;
}

const frame = (seq, bytes = [0x16, 0x03, 0x01]) => ({ seq, data: base64url(bytes) });
const keys = (value) => Object.keys(value).sort();

/** A host and a controller of one account, each with its stream, `ready` already read. */
async function pair(options = {}) {
  const server = await start(options);
  const host = await signIn(server, BOTH, { device_name: 'Workstation' });
  const controller = await signIn(server, BOTH, { device_name: 'Laptop' });
  host.hostId = `hst_${host.id.slice(4)}`;
  host.key = spki();
  assert.equal((await json(server, host.token, 'PUT', '/hosts/self', { protocol: 'nano-host/1', identitySpki: host.key })).status, 200);
  host.stream = await openStream(server, host.token);
  controller.stream = await openStream(server, controller.token);
  for (const side of [host, controller]) assert.equal((await side.stream.next()).type, 'ready');
  return { server, host, controller };
}

const openChannel = (server, controller, host, body = { purpose: 'pairing' }) =>
  json(server, controller.token, 'POST', '/hosts/channels', { hostId: host.hostId, ...body });

describe('capability and scopes', () => {
  it('is off by default: no capability, no role scopes, no relay endpoints', async () => {
    const server = await start({ executionHosts: false });
    const meta = await (await fetch(new URL(`${API}/meta`, server.origin))).json();
    assert.equal(meta.capabilities.executionHosts, false);
    const metadata = await (await fetch(new URL('/.well-known/oauth-authorization-server', server.origin))).json();
    assert.deepEqual(metadata.scopes_supported, ['openid', 'profile', 'offline_access', 'nano.desktop']);
    assert.deepEqual(await signIn(server, BOTH), { refused: 'invalid_scope' });
    const plain = await signIn(server, NO_ROLE);
    for (const [method, path] of [['GET', '/hosts'], ['GET', '/hosts/stream'], ['PUT', '/hosts/self']]) {
      const answer = await json(server, plain.token, method, path, method === 'PUT' ? {} : undefined);
      assert.equal(answer.status, 403, path);
      assert.ok(['scope_missing', 'feature_not_in_plan'].includes(answer.body.error.code), path);
    }
    assert.equal((await json(server, plain.token, 'POST', '/hosts/channels/x/frames', { frames: [] })).body.error.code, 'feature_not_in_plan');
  });

  it('advertises the roles and grants them only on top of nano.desktop', async () => {
    const server = await start();
    assert.equal((await (await fetch(new URL(`${API}/meta`, server.origin))).json()).capabilities.executionHosts, true);
    const metadata = await (await fetch(new URL('/.well-known/oauth-authorization-server', server.origin))).json();
    assert.deepEqual(metadata.scopes_supported.slice(-2), ['nano.desktop.host', 'nano.desktop.control']);
    assert.deepEqual(await signIn(server, 'openid nano.desktop.host'), { refused: 'invalid_scope' });
    assert.deepEqual(await signIn(server, 'openid profile nano.desktop.control'), { refused: 'invalid_scope' });
    assert.deepEqual(await signIn(server, `${BOTH} nano.admin`), { refused: 'invalid_scope' });
    assert.equal((await signIn(server, BOTH)).scope, BOTH);
  });

  it('answers a missing role with scope_missing on every route, and an unknown route with 404', async () => {
    const server = await start();
    const noRole = await signIn(server, NO_ROLE);
    const hostOnly = await signIn(server, HOST_ONLY);
    const controlOnly = await signIn(server, CONTROL_ONLY);
    const id = grantId();
    const host = `hst_${base64url(crypto.randomBytes(16))}`;
    const routes = [
      ['PUT', '/hosts/self', { protocol: 'nano-host/1', identitySpki: spki() }, [noRole, controlOnly]],
      ['DELETE', '/hosts/self', undefined, [noRole, controlOnly]],
      ['PUT', `/hosts/self/grants/${id}`, { controllerDeviceId: controlOnly.id }, [noRole, controlOnly]],
      ['DELETE', `/hosts/self/grants/${id}`, undefined, [noRole, controlOnly]],
      ['GET', '/hosts', undefined, [noRole, hostOnly]],
      ['POST', '/hosts/channels', { hostId: host, purpose: 'pairing' }, [noRole, hostOnly]],
      ['DELETE', `/hosts/${host}/grants/${id}`, undefined, [noRole, hostOnly]],
      ['GET', '/hosts/stream', undefined, [noRole]],
      ['POST', '/hosts/channels/abc/frames', { frames: [frame(1)] }, [noRole]],
      ['DELETE', '/hosts/channels/abc', undefined, [noRole]],
    ];
    for (const [method, path, body, denied] of routes) {
      for (const who of denied) {
        const answer = await json(server, who.token, method, path, body);
        assert.equal(answer.status, 403, `${method} ${path} as ${who.scope}`);
        assert.equal(answer.body.error.code, 'scope_missing', `${method} ${path}`);
        assert.equal(answer.body.error.retryable, false);
      }
    }
    assert.equal((await json(server, null, 'GET', '/hosts')).status, 401);
    assert.equal((await json(server, hostOnly.token, 'GET', '/hosts/nothing/here/at/all')).status, 404);
  });

  it('keeps the account bearer rules: client version and a signed-out device', async () => {
    const server = await start();
    const device = await signIn(server, BOTH);
    const old = await call(server, device.token, 'GET', '/hosts', undefined, { 'x-nano-client': 'nano-desktop/0.1.0' });
    assert.equal(old.status, 426);
    assert.equal((await json(server, device.token, 'DELETE', `/devices/${device.id}`)).status, 204);
    const answer = await json(server, device.token, 'GET', '/hosts');
    assert.equal(answer.status, 401);
    assert.equal(answer.body.error.code, 'device_revoked');
  });
});

describe('directory: discovery and enrollment', () => {
  it('registers a host, lists it with the wire shape of the fixture and enrolls a grant', async () => {
    const server = await start();
    const host = await signIn(server, BOTH, { device_name: 'Workstation' });
    const controller = await signIn(server, BOTH, { device_name: 'Laptop' });
    assert.match(host.id, /^dev_[A-Za-z0-9_-]{22}$/);
    const key = spki();
    const put = await json(server, host.token, 'PUT', '/hosts/self', { protocol: 'nano-host/1', identitySpki: key });
    assert.equal(put.status, 200);
    assert.deepEqual(keys(put.body), keys(FIXTURE.putHostSelf.response));
    assert.deepEqual(put.body, { hostId: `hst_${host.id.slice(4)}`, accountId: host.user });
    assert.deepEqual(await json(server, host.token, 'PUT', '/hosts/self', { protocol: 'nano-host/1', identitySpki: key }), put, 'idempotent');

    const before = await json(server, controller.token, 'GET', '/hosts');
    assert.deepEqual(keys(before.body.hosts[0]), keys(FIXTURE.listHosts.response.hosts[1]));
    assert.deepEqual(before.body.hosts, [{ hostId: put.body.hostId, deviceId: host.id, name: 'Workstation', identitySpki: key, online: false }]);

    const id = grantId();
    const grant = await json(server, host.token, 'PUT', `/hosts/self/grants/${id}`, { controllerDeviceId: controller.id });
    assert.equal(grant.status, 204);
    assert.equal((await json(server, host.token, 'PUT', `/hosts/self/grants/${id}`, { controllerDeviceId: controller.id })).status, 204, 'idempotent');
    assert.equal((await json(server, controller.token, 'GET', '/hosts')).body.hosts[0].grantId, id);
    assert.equal((await json(server, host.token, 'GET', '/hosts')).body.hosts[0].grantId, undefined, 'a grant is per controller');
  });

  it('refuses malformed registrations, unknown or unfit controllers and conflicting grants', async () => {
    const server = await start();
    const host = await signIn(server, BOTH);
    const controller = await signIn(server, BOTH);
    const noControl = await signIn(server, HOST_ONLY);
    const stranger = await signIn(server, BOTH, { synthetic_account: 'usr_other' });
    for (const bad of [
      {},
      { protocol: 'nano-host/2', identitySpki: spki() },
      { protocol: 'nano-host/1', identitySpki: 'MCowBQYDK2VwAyEAGb9ECWmEzf6FQbrBZ9w7lshQhqowtrbLDFw4rXAxZuE=' },
      { protocol: 'nano-host/1', identitySpki: base64url(Buffer.alloc(44, 1)) },
    ]) {
      const answer = await json(server, host.token, 'PUT', '/hosts/self', bad);
      assert.equal(answer.status, 400);
      assert.equal(answer.body.error.code, 'invalid_request');
    }
    const id = grantId();
    const body = { controllerDeviceId: controller.id };
    assert.equal((await json(server, host.token, 'PUT', `/hosts/self/grants/${id}`, body)).body.error.code, 'host_not_found', 'a grant needs a host record');
    assert.equal((await json(server, host.token, 'PUT', '/hosts/self', { protocol: 'nano-host/1', identitySpki: spki() })).status, 200);
    assert.equal((await json(server, host.token, 'PUT', '/hosts/self/grants/hgr_short', body)).status, 400);
    assert.equal((await json(server, host.token, 'PUT', `/hosts/self/grants/${id}`, { controllerDeviceId: 'dev_x' })).status, 400);
    for (const device of [noControl.id, stranger.id, host.id, `dev_${base64url(crypto.randomBytes(16))}`]) {
      const answer = await json(server, host.token, 'PUT', `/hosts/self/grants/${id}`, { controllerDeviceId: device });
      assert.equal(answer.status, 404, device);
      assert.equal(answer.body.error.code, 'grant_not_found');
    }
    assert.equal((await json(server, host.token, 'PUT', `/hosts/self/grants/${id}`, body)).status, 204);
    const other = await signIn(server, BOTH);
    const conflict = await json(server, host.token, 'PUT', `/hosts/self/grants/${id}`, { controllerDeviceId: other.id });
    assert.equal(conflict.status, 409, 'the same grant id for another controller');
    assert.equal((await json(server, host.token, 'PUT', `/hosts/self/grants/${grantId()}`, body)).status, 409, 'a second grant for the same controller');
  });

  it('voids every grant on a new identity key and removes the host on DELETE self', async () => {
    const server = await start();
    const host = await signIn(server, BOTH);
    const controller = await signIn(server, BOTH);
    await json(server, host.token, 'PUT', '/hosts/self', { protocol: 'nano-host/1', identitySpki: spki() });
    await json(server, host.token, 'PUT', `/hosts/self/grants/${grantId()}`, { controllerDeviceId: controller.id });
    assert.ok((await json(server, controller.token, 'GET', '/hosts')).body.hosts[0].grantId);
    const rotated = spki();
    await json(server, host.token, 'PUT', '/hosts/self', { protocol: 'nano-host/1', identitySpki: rotated });
    const [item] = (await json(server, controller.token, 'GET', '/hosts')).body.hosts;
    assert.equal(item.identitySpki, rotated);
    assert.equal(item.grantId, undefined);
    assert.equal((await json(server, host.token, 'DELETE', '/hosts/self')).status, 204);
    assert.equal((await json(server, host.token, 'DELETE', '/hosts/self')).status, 204, 'idempotent');
    assert.deepEqual((await json(server, controller.token, 'GET', '/hosts')).body.hosts, []);
  });

  it('keeps accounts apart and hides hosts of signed-out devices', async () => {
    const server = await start();
    const host = await signIn(server, BOTH);
    const mine = await signIn(server, BOTH);
    const theirs = await signIn(server, BOTH, { synthetic_account: 'usr_other' });
    assert.equal(theirs.user, 'usr_synthetic01', 'the account of /me is the fixture one; the relay uses the family account');
    await json(server, host.token, 'PUT', '/hosts/self', { protocol: 'nano-host/1', identitySpki: spki() });
    assert.equal((await json(server, mine.token, 'GET', '/hosts')).body.hosts.length, 1);
    assert.deepEqual((await json(server, theirs.token, 'GET', '/hosts')).body.hosts, []);
    const hostId = `hst_${host.id.slice(4)}`;
    const foreign = await json(server, theirs.token, 'POST', '/hosts/channels', { hostId, purpose: 'pairing' });
    assert.equal(foreign.status, 404);
    assert.equal(foreign.body.error.code, 'host_not_found');
    assert.equal((await json(server, theirs.token, 'DELETE', `/hosts/${hostId}/grants/${grantId()}`)).body.error.code, 'host_not_found');
    assert.equal((await json(server, host.token, 'DELETE', `/devices/${host.id}`)).status, 204);
    assert.deepEqual((await json(server, mine.token, 'GET', '/hosts')).body.hosts, []);
  });
});

describe('two connections through the relay', () => {
  it('delivers a pairing channel both ways, in order, with the fixture event shapes', async () => {
    const { server, host, controller } = await pair();
    assert.equal(host.stream.response.headers.get('content-type'), 'text/event-stream');
    assert.equal(host.stream.response.headers.get('cache-control'), 'no-store');
    assert.equal((await json(server, controller.token, 'GET', '/hosts')).body.hosts[0].online, true);

    const opened = await openChannel(server, controller, host);
    assert.equal(opened.status, 200);
    assert.deepEqual(keys(opened.body), keys(FIXTURE.openChannel.pairing.response));
    assert.match(opened.body.channelId, /^[A-Za-z0-9_-]+$/);
    const notice = await host.stream.next();
    assert.deepEqual(notice, { type: 'channel-open', channelId: opened.body.channelId, purpose: 'pairing', hostId: host.hostId, controllerDeviceId: controller.id });
    assert.deepEqual(keys(notice), keys(FIXTURE.streamEvents[1]));
    await controller.stream.quiet();

    const channel = `/hosts/channels/${opened.body.channelId}/frames`;
    const toHost = await json(server, controller.token, 'POST', channel, { frames: [frame(1), frame(2, [0x17, 0x03, 0x03])] });
    assert.deepEqual(toHost, { status: 200, body: { status: 'delivered' } });
    const delivered = await host.stream.next();
    assert.deepEqual(delivered, { type: 'frames', channelId: opened.body.channelId, frames: [frame(1), frame(2, [0x17, 0x03, 0x03])] });
    assert.deepEqual(keys(delivered), keys(FIXTURE.streamEvents[3]));

    assert.equal((await json(server, host.token, 'POST', channel, { frames: [frame(1, [0x16, 0x03, 0x03])] })).status, 200);
    assert.deepEqual(await controller.stream.next(), { type: 'frames', channelId: opened.body.channelId, frames: [frame(1, [0x16, 0x03, 0x03])] });
    // Each direction numbers on its own: 3 follows 2 on the controller's side.
    assert.equal((await json(server, controller.token, 'POST', channel, { frames: [frame(3)] })).status, 200);
    assert.equal((await host.stream.next()).frames[0].seq, 3);
  });

  it('opens a grant channel only for the exact grant, host and controller', async () => {
    const { server, host, controller } = await pair();
    const second = await signIn(server, BOTH, { device_name: 'Tablet' });
    const id = grantId();
    assert.equal((await json(server, host.token, 'PUT', `/hosts/self/grants/${id}`, { controllerDeviceId: controller.id })).status, 204);
    // The directory change reaches every stream of the account.
    for (const side of [host, controller]) assert.deepEqual(await side.stream.next(), { type: 'host-changed', hostId: host.hostId });

    const wrongId = await openChannel(server, controller, host, { purpose: 'grant', grantId: grantId() });
    assert.equal(wrongId.body.error.code, 'grant_not_found');
    const secondStream = await openStream(server, second.token);
    assert.equal((await secondStream.next()).type, 'ready');
    const notMine = await openChannel(server, second, host, { purpose: 'grant', grantId: id });
    assert.equal(notMine.status, 404, 'another controller cannot use this grant');
    assert.equal(notMine.body.error.code, 'grant_not_found');
    assert.equal((await openChannel(server, controller, host, { purpose: 'grant' })).status, 400, 'grant needs a grant id');
    assert.equal((await openChannel(server, controller, host, { purpose: 'pairing', grantId: id })).status, 400, 'pairing takes none');
    assert.equal((await openChannel(server, controller, host, { purpose: 'other' })).status, 400);
    assert.equal((await json(server, controller.token, 'POST', '/hosts/channels', { hostId: 'hst_short', purpose: 'pairing' })).status, 400);
    assert.equal((await json(server, host.token, 'POST', '/hosts/channels', { hostId: host.hostId, purpose: 'pairing' })).body.error.code, 'host_not_found', 'a host is no controller of itself');

    const opened = await openChannel(server, controller, host, { purpose: 'grant', grantId: id });
    assert.equal(opened.status, 200);
    const notice = await host.stream.next();
    assert.deepEqual(notice, { type: 'channel-open', channelId: opened.body.channelId, purpose: 'grant', hostId: host.hostId, controllerDeviceId: controller.id, grantId: id });
    assert.deepEqual(keys(notice), keys(FIXTURE.streamEvents[2]));
    assert.equal((await json(server, controller.token, 'GET', '/hosts')).body.hosts[0].grantId, id);
    // The other controller still has a pairing channel; the grant stays the first one's.
    assert.equal((await openChannel(server, second, host)).status, 200);
    assert.equal((await host.stream.next()).controllerDeviceId, second.id);

    // Revoking the grant, from any Desktop of the owner, closes its channel and tells the account.
    const channelId = opened.body.channelId;
    assert.equal((await json(server, controller.token, 'DELETE', `/hosts/${host.hostId}/grants/${id}`)).status, 204);
    const events = [await host.stream.next(), await host.stream.next()];
    assert.ok(events.some((event) => event.type === 'channel-closed' && event.channelId === channelId));
    assert.ok(events.some((event) => event.type === 'grant-revoked' && event.grantId === id && event.hostId === host.hostId));
    assert.deepEqual(keys(events.find((event) => event.type === 'grant-revoked')), keys(FIXTURE.streamEvents[5]));
    assert.equal((await json(server, controller.token, 'POST', `/hosts/channels/${channelId}/frames`, { frames: [frame(1)] })).body.error.code, 'channel_closed');
    assert.equal((await json(server, controller.token, 'DELETE', `/hosts/${host.hostId}/grants/${id}`)).status, 204, 'idempotent');
    assert.equal((await json(server, host.token, 'DELETE', `/hosts/self/grants/${id}`)).status, 204);
  });

  it('closes a channel on any frame the contract refuses, and tells both parties', async () => {
    const { server, host, controller } = await pair();
    const refused = [...FIXTURE.refusedFrames.map((entry) => entry.frame), frame(2), { seq: 1, data: 'AAA' + '=' }];
    for (const bad of refused) {
      const { body } = await openChannel(server, controller, host);
      await host.stream.next();
      const path = `/hosts/channels/${body.channelId}/frames`;
      const answer = await json(server, controller.token, 'POST', path, { frames: [bad] });
      assert.equal(answer.status, 404, JSON.stringify(bad));
      assert.equal(answer.body.error.code, 'channel_closed');
      for (const side of [host, controller]) assert.deepEqual(await side.stream.next(), { type: 'channel-closed', channelId: body.channelId });
      assert.equal((await json(server, host.token, 'POST', path, { frames: [frame(1)] })).body.error.code, 'channel_closed');
    }
    // Repeated, missing, reordered and empty batches.
    for (const frames of [[frame(1), frame(1)], [frame(1), frame(3)], [frame(2), frame(1)], [], [null]]) {
      const { body } = await openChannel(server, controller, host);
      await host.stream.next();
      const answer = await json(server, controller.token, 'POST', `/hosts/channels/${body.channelId}/frames`, { frames });
      assert.equal(answer.status, 404, JSON.stringify(frames));
      assert.equal((await host.stream.next()).type, 'channel-closed');
      assert.equal((await controller.stream.next()).type, 'channel-closed');
    }
    // A body that is no frames envelope closes it too (but is a 400).
    for (const garbage of [{}, { frames: 'x' }, { frames: [{ seq: 'one', data: 'FgMB' }] }, { frames: [7] }]) {
      const { body } = await openChannel(server, controller, host);
      await host.stream.next();
      assert.equal((await json(server, controller.token, 'POST', `/hosts/channels/${body.channelId}/frames`, garbage)).status, 400);
      assert.equal((await host.stream.next()).type, 'channel-closed');
      assert.equal((await controller.stream.next()).type, 'channel-closed');
    }
  });

  it('lets only the two parties of a channel send on it or close it', async () => {
    const { server, host, controller } = await pair();
    const bystander = await signIn(server, BOTH, { device_name: 'Bystander' });
    const stranger = await signIn(server, BOTH, { synthetic_account: 'usr_other' });
    const bystanderStream = await openStream(server, bystander.token);
    const strangerStream = await openStream(server, stranger.token);
    await bystanderStream.next();
    await strangerStream.next();

    const { body } = await openChannel(server, controller, host);
    await host.stream.next();
    const path = `/hosts/channels/${body.channelId}`;
    for (const outsider of [bystander, stranger]) {
      const post = await json(server, outsider.token, 'POST', `${path}/frames`, { frames: [frame(1)] });
      assert.equal(post.status, 404);
      assert.equal(post.body.error.code, 'channel_closed');
      assert.equal((await json(server, outsider.token, 'DELETE', path)).status, 204, 'closing is a no-op for a non-party');
      // A malformed body from a non-party must not close it either.
      assert.equal((await json(server, outsider.token, 'POST', `${path}/frames`, { frames: 'x' })).status, 400);
    }
    await host.stream.quiet();
    await controller.stream.quiet();
    assert.equal((await json(server, controller.token, 'POST', `${path}/frames`, { frames: [frame(1)] })).status, 200, 'still open, numbering untouched');
    assert.equal((await host.stream.next()).type, 'frames');
    await bystanderStream.quiet(50);
    await strangerStream.quiet(50);

    // A party closes it: both streams hear it once.
    assert.equal((await json(server, host.token, 'DELETE', path)).status, 204);
    for (const side of [host, controller]) assert.deepEqual(await side.stream.next(), { type: 'channel-closed', channelId: body.channelId });
    assert.equal((await json(server, controller.token, 'DELETE', path)).status, 204, 'closing a closed channel is fine');
    await host.stream.quiet(50);
  });

  it('does not cross accounts on the stream: no notices, no grants, no channel', async () => {
    const { server, host, controller } = await pair();
    const stranger = await signIn(server, BOTH, { synthetic_account: 'usr_other' });
    const strangerStream = await openStream(server, stranger.token);
    assert.deepEqual(await strangerStream.next(), { type: 'ready', grants: [] });
    await json(server, host.token, 'PUT', `/hosts/self/grants/${grantId()}`, { controllerDeviceId: controller.id });
    assert.equal((await host.stream.next()).type, 'host-changed');
    await strangerStream.quiet();
    // The stranger's stream is no peer of the host's: no channel, whatever is asked.
    assert.equal((await openChannel(server, stranger, host)).body.error.code, 'host_not_found');
  });

  it('answers peer_offline when the host has no live stream, and when the controller has none', async () => {
    const { server, host, controller } = await pair();
    host.stream.close();
    for (let attempt = 0; attempt < 40; attempt += 1) {
      if (!(await json(server, controller.token, 'GET', '/hosts')).body.hosts[0].online) break;
      await sleep(25);
    }
    const offline = await openChannel(server, controller, host);
    assert.equal(offline.status, 409);
    assert.equal(offline.body.error.code, 'peer_offline');
    assert.equal(offline.body.error.retryable, false);

    const lone = await signIn(server, BOTH);
    const none = await json(server, lone.token, 'POST', '/hosts/channels', { hostId: host.hostId, purpose: 'pairing' });
    assert.equal(none.body.error.code, 'peer_offline', 'a controller without its own stream cannot open a channel');
  });

  it('keeps one stream per device: a newer one replaces the older and retires its channels', async () => {
    const { server, host, controller } = await pair();
    const { body } = await openChannel(server, controller, host);
    await host.stream.next();
    const newer = await openStream(server, host.token);
    assert.equal((await newer.next()).type, 'ready');
    await host.stream.end();
    assert.deepEqual(await controller.stream.next(), { type: 'channel-closed', channelId: body.channelId });
    assert.equal((await json(server, controller.token, 'POST', `/hosts/channels/${body.channelId}/frames`, { frames: [frame(1)] })).body.error.code, 'channel_closed');
    assert.equal((await openChannel(server, controller, host)).status, 200, 'the new stream serves new channels');
    assert.equal((await newer.next()).type, 'channel-open');
  });

  it('closes everything of a revoked device and refuses it afterwards', async () => {
    const { server, host, controller } = await pair();
    const { body } = await openChannel(server, controller, host);
    await host.stream.next();
    assert.equal((await json(server, host.token, 'DELETE', `/devices/${controller.id}`)).status, 204);
    await controller.stream.end();
    assert.deepEqual(await host.stream.next(), { type: 'channel-closed', channelId: body.channelId });
    const refused = await json(server, controller.token, 'GET', '/hosts');
    assert.equal(refused.status, 401);
    assert.equal(refused.body.error.code, 'device_revoked');
    const stream = await openStream(server, controller.token);
    assert.equal(stream.status, 401);
    assert.equal((await openChannel(server, controller, host)).body.error.code, 'device_revoked');
    assert.equal((await json(server, host.token, 'GET', '/hosts')).body.hosts[0].online, true);

    // A revoked host drops out of discovery and ends its own stream.
    const other = await signIn(server, BOTH);
    assert.equal((await json(server, other.token, 'GET', '/hosts')).body.hosts.length, 1);
    assert.equal((await json(server, other.token, 'DELETE', `/devices/${host.id}`)).status, 204);
    await host.stream.end();
    assert.deepEqual((await json(server, other.token, 'GET', '/hosts')).body.hosts, []);
  });

  it('does not list a grant of a signed-out controller in `ready`', async () => {
    const { server, host, controller } = await pair();
    await json(server, host.token, 'PUT', `/hosts/self/grants/${grantId()}`, { controllerDeviceId: controller.id });
    const live = await openStream(server, host.token);
    assert.equal((await live.next()).grants.length, 1);
    await json(server, host.token, 'DELETE', `/devices/${controller.id}`);
    const fresh = await openStream(server, host.token);
    assert.deepEqual(await fresh.next(), { type: 'ready', grants: [] });
  });

  it('ends a stream with its access token and refuses the old token afterwards', async () => {
    const { server, host, controller } = await pair({ accessTtlSeconds: 3 });
    const { body } = await openChannel(server, controller, host);
    await host.stream.next();
    await host.stream.end(6000);
    await controller.stream.end(1000);
    const refused = await json(server, controller.token, 'GET', '/hosts');
    assert.equal(refused.status, 401);
    assert.equal(refused.body.error.code, 'token_expired');
    assert.ok(body.channelId);
  });

  it('sends keepalive comments while silent', async () => {
    const { host } = await pair({ pingIntervalMs: 30 });
    const deadline = Date.now() + 2000;
    while (host.stream.comments < 2 && Date.now() < deadline) await sleep(20);
    assert.ok(host.stream.comments >= 2);
    assert.deepEqual(host.stream.events, []);
  });

  it('rejects a non-JSON body and a body above the 2 MiB cap', async () => {
    const { server, host, controller } = await pair();
    const { body } = await openChannel(server, controller, host);
    await host.stream.next();
    const text = await call(server, controller.token, 'POST', `/hosts/channels/${body.channelId}/frames`, undefined, { 'content-type': 'text/plain' });
    assert.equal(text.status, 400);
    assert.equal((await host.stream.next()).type, 'channel-closed', 'a bad body from a party ends the channel');

    // Declared length only: the server answers before reading, then ends the connection.
    const answer = await new Promise((resolve, reject) => {
      const req = http.request(
        { host: '127.0.0.1', port: server.port, method: 'PUT', path: `${API}/hosts/self`, headers: { authorization: `Bearer ${host.token}`, 'x-nano-client': CLIENT, 'content-type': 'application/json', 'content-length': String(2 * 1024 * 1024 + 1) } },
        (res) => {
          let data = '';
          res.on('data', (chunk) => (data += chunk));
          res.on('end', () => {
            req.destroy();
            resolve({ status: res.statusCode, connection: res.headers.connection, body: JSON.parse(data) });
          });
        },
      );
      req.on('error', reject);
      req.flushHeaders();
    });
    assert.equal(answer.status, 413);
    assert.equal(answer.body.error.code, 'payload_too_large');
    assert.equal(answer.connection, 'close');
  });
});
