// Synthetic execution-host relay (ADR-080, contracts/nano-hosts-v1.ts).
//
// A port of the rendezvous of `NanoDesktopHostRelay` / `NanoDesktopHostProtocol`
// of the Nano server: the same wire checks, the same ACL on a channel and the
// same closure rules, in memory and in one process. It sees only
// `{channelId, seq, data}`; `data` is opaque base64url and is never parsed or
// logged. This module has no HTTP: `server.mjs` owns the routes and feeds it
// `access` records `{ userId, deviceId, scopes, expiresAt }`.

import crypto from 'node:crypto';

export const HOST_PROTOCOL = 'nano-host/1';
/** `MAX_API_BODY` of the Desktop API (2 MiB); the relay cap of nano-hosts-v1.ts. */
export const MAX_API_BODY = 2 * 1024 * 1024;
export const SCOPE_HOST = 'nano.desktop.host';
export const SCOPE_CONTROL = 'nano.desktop.control';
const MAX_SEQUENCE = Number.MAX_SAFE_INTEGER;
const BASE64URL = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_';
const SPKI_PREFIX = Buffer.from('302a300506032b6570032100', 'hex');

/** Canonical, unpadded base64url: no stray alphabet, no length 1 mod 4, zero trailing bits. */
export function isOpaqueData(value) {
  if (typeof value !== 'string' || value.length === 0 || value.length % 4 === 1) return false;
  for (const ch of value) if (!BASE64URL.includes(ch)) return false;
  const last = BASE64URL.indexOf(value[value.length - 1]);
  switch (value.length % 4) {
    case 2:
      return (last & 15) === 0;
    case 3:
      return (last & 3) === 0;
    default:
      return true;
  }
}

const isId = (value, prefix) => typeof value === 'string' && value.length === 26 && value.startsWith(prefix) && isOpaqueData(value.slice(4));
export const isHostId = (value) => isId(value, 'hst_');
export const isDeviceId = (value) => isId(value, 'dev_');
export const isGrantId = (value) => isId(value, 'hgr_');
export const hostIdOf = (deviceId) => `hst_${deviceId.slice('dev_'.length)}`;
export const deviceIdOf = (hostId) => `dev_${hostId.slice('hst_'.length)}`;

/** An Ed25519 SubjectPublicKeyInfo: 44 bytes, so 59 base64url characters. */
export function isSpki(value) {
  return typeof value === 'string' && value.length === 59 && isOpaqueData(value) && Buffer.from(value, 'base64url').subarray(0, SPKI_PREFIX.length).equals(SPKI_PREFIX);
}

/**
 * One device's Server-Sent Events stream. `write(text)` resolves once the text
 * is flushed to the socket and rejects when it cannot be (that is the
 * backpressure the frames POST waits for).
 */
export class HostStream {
  #write;
  #stopped = false;
  #started = false;
  #waiters = [];
  #stopListeners = [];
  #failOnStop;
  #stopFailure = new Promise((_, reject) => {
    this.#failOnStop = reject;
  });

  constructor(access, write) {
    this.access = access;
    this.#write = write;
    this.#stopFailure.catch(() => {});
  }

  get stopped() {
    return this.#stopped;
  }

  isActive(now) {
    return !this.#stopped && this.access.expiresAt > now();
  }

  onStop(listener) {
    if (this.#stopped) listener();
    else this.#stopListeners.push(listener);
  }

  stop() {
    if (this.#stopped) return;
    this.#stopped = true;
    this.#failOnStop(new Error('stopped'));
    for (const wake of this.#waiters.splice(0)) wake();
    for (const listener of this.#stopListeners.splice(0)) listener();
  }

  /** Sends the first event. Notices sent before it wait for it, so `ready` is always first. */
  async start(ready) {
    if (this.#stopped || !(await this.#flush(ready))) return false;
    this.#started = true;
    for (const wake of this.#waiters.splice(0)) wake();
    return true;
  }

  /** `notice === null` is a keepalive comment. Resolves `false` when the stream ended or `signal` aborted. */
  async send(notice, signal = undefined) {
    if (!this.#started) {
      await new Promise((resolve) => {
        this.#waiters.push(resolve);
        signal?.addEventListener('abort', resolve, { once: true });
      });
    }
    if (this.#stopped || signal?.aborted) return false;
    const done = await this.#flush(notice);
    return done && !this.#stopped && !signal?.aborted;
  }

  async #flush(notice) {
    const text = notice === null ? ': keepalive\n\n' : `data: ${JSON.stringify(notice)}\n\n`;
    try {
      await Promise.race([this.#write(text), this.#stopFailure]);
      return true;
    } catch {
      // The response may already hold part of this event: the stream is over.
      this.stop();
      return false;
    }
  }
}

class Channel {
  constructor(id, hostId, grantId, controller, host) {
    this.id = id;
    this.hostId = hostId;
    this.grantId = grantId;
    this.controller = controller;
    this.host = host;
    this.abort = new AbortController();
    this.toHost = { next: 1, sending: false };
    this.toController = { next: 1, sending: false };
  }

  hasStream(stream) {
    return stream !== undefined && (this.controller === stream || this.host === stream);
  }

  /** The caller's peer and sending direction, or `null` when the caller is no party with the right role. */
  identify(access) {
    const same = (stream) => stream.access.deviceId === access.deviceId && stream.access.userId === access.userId;
    if (same(this.controller) && access.scopes.has(SCOPE_CONTROL)) return { peer: this.host, direction: this.toHost };
    if (same(this.host) && access.scopes.has(SCOPE_HOST)) return { peer: this.controller, direction: this.toController };
    return null;
  }
}

export class HostRelay {
  #now;
  #streams = new Map();
  #channels = new Map();
  #accepting = true;

  constructor(now) {
    this.#now = now;
  }

  isOnline(deviceId) {
    const stream = this.#streams.get(deviceId);
    return Boolean(stream?.isActive(this.#now) && stream.access.scopes.has(SCOPE_HOST));
  }

  /** `false` when the backend is closing or the stream is already inactive. */
  attach(stream) {
    if (!this.#accepting || !stream.isActive(this.#now)) return false;
    const previous = this.#streams.get(stream.access.deviceId);
    this.#streams.set(stream.access.deviceId, stream);
    const retired = this.#removeChannels((channel) => channel.hasStream(previous));
    previous?.stop();
    this.#notifyClosed(retired);
    return true;
  }

  detach(stream) {
    if (this.#streams.get(stream.access.deviceId) === stream) {
      this.#streams.delete(stream.access.deviceId);
      this.#notifyClosed(this.#removeChannels((channel) => channel.hasStream(stream)));
    }
    stream.stop();
  }

  /** A revoked or signed-out device loses its stream and every channel on it. */
  disconnectDevice(deviceId) {
    const stream = this.#streams.get(deviceId);
    if (!stream) return;
    this.#streams.delete(deviceId);
    const retired = this.#removeChannels((channel) => channel.hasStream(stream));
    stream.stop();
    this.#notifyClosed(retired);
  }

  stopAll() {
    this.#accepting = false;
    const streams = [...this.#streams.values()];
    const channels = [...this.#channels.values()];
    this.#streams.clear();
    this.#channels.clear();
    for (const stream of streams) stream.stop();
    for (const channel of channels) channel.abort.abort();
  }

  hostChanged(userId, hostId, retireChannels) {
    this.#notifyClosed(this.#removeChannels((channel) => retireChannels && channel.hostId === hostId));
    this.#notify(userId, { type: 'host-changed', hostId });
  }

  grantRevoked(userId, hostId, grantId) {
    this.#notifyClosed(this.#removeChannels((channel) => channel.hostId === hostId && channel.grantId === grantId));
    this.#notify(userId, { type: 'grant-revoked', hostId, grantId });
  }

  /** The new channel id, or `null` when either side has no live stream or the roles do not fit. */
  async open(access, hostDeviceId, hostId, grantId, signal) {
    const controller = this.#streams.get(access.deviceId);
    const host = this.#streams.get(hostDeviceId);
    if (
      !this.#accepting ||
      !this.#current(access) ||
      !controller ||
      !host ||
      controller === host ||
      controller.access.userId !== access.userId ||
      host.access.userId !== access.userId ||
      !controller.isActive(this.#now) ||
      !host.isActive(this.#now) ||
      !controller.access.scopes.has(SCOPE_CONTROL) ||
      !host.access.scopes.has(SCOPE_HOST)
    ) {
      return null;
    }
    const channel = new Channel(crypto.randomBytes(16).toString('base64url'), hostId, grantId, controller, host);
    this.#channels.set(channel.id, channel);
    const notice =
      grantId === null
        ? { type: 'channel-open', channelId: channel.id, purpose: 'pairing', hostId, controllerDeviceId: access.deviceId }
        : { type: 'channel-open', channelId: channel.id, purpose: 'grant', hostId, controllerDeviceId: access.deviceId, grantId };
    const linked = AbortSignal.any([signal, channel.abort.signal]);
    if ((await host.send(notice, linked)) && !linked.aborted) return channel.id;
    this.#retire((current) => current === channel);
    return null;
  }

  /**
   * Delivers one batch to the peer and answers after writing it there. Frames
   * must be exactly the next numbers of the caller's direction, with opaque
   * data, one POST in flight per direction; anything else retires the channel.
   */
  async forward(access, channelId, frames, signal) {
    const channel = this.#channels.get(channelId);
    const side = this.#current(access) && channel ? channel.identify(access) : null;
    if (!channel || !side) return false;
    const { peer, direction } = side;
    let next = direction.next;
    const admitted =
      channel.controller.isActive(this.#now) &&
      channel.host.isActive(this.#now) &&
      !direction.sending &&
      frames.length > 0 &&
      frames.every((frame) => frame !== null && frame.seq === next++ && frame.seq <= MAX_SEQUENCE && isOpaqueData(frame.data));
    if (!admitted) {
      this.#channels.delete(channelId);
      this.#notifyClosed([channel]);
      return false;
    }
    direction.next = next;
    direction.sending = true;
    const linked = AbortSignal.any([signal, channel.abort.signal]);
    const delivered =
      (await peer.send({ type: 'frames', channelId, frames: frames.map((frame) => ({ seq: frame.seq, data: frame.data })) }, linked)) && !linked.aborted;
    if (!delivered) this.#retire((current) => current === channel);
    direction.sending = false;
    return delivered && this.#channels.get(channelId) === channel;
  }

  close(access, channelId) {
    if (this.#current(access)) this.#retire((channel) => channel.id === channelId && channel.identify(access) !== null);
  }

  #current(access) {
    return access.expiresAt > this.#now();
  }

  #retire(predicate) {
    this.#notifyClosed(this.#removeChannels(predicate));
  }

  #removeChannels(predicate) {
    const retired = [...this.#channels.values()].filter(predicate);
    for (const channel of retired) this.#channels.delete(channel.id);
    return retired;
  }

  #notifyClosed(channels) {
    for (const channel of channels) {
      channel.abort.abort();
      const notice = { type: 'channel-closed', channelId: channel.id };
      void channel.controller.send(notice);
      void channel.host.send(notice);
    }
  }

  #notify(userId, notice) {
    for (const stream of this.#streams.values()) if (stream.access.userId === userId) void stream.send(notice);
  }
}
