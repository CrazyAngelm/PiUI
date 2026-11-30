# Synthetic Nano development server

A zero-dependency stand-in for the Nano server's desktop API
(`contracts/nano-server-v1.ts`, `docs/NANO_DESKTOP_API.md`). It exists for
development and E2E runs of Nano Desktop. Every value is synthetic and comes
from `contracts/fixtures/nano-server-v1.json`; no model, account or payment is
involved, and every page says "Synthetic Nano development server".

Node 22 or newer. It binds `127.0.0.1` only, answers only its exact
`127.0.0.1:<port>` host, and never logs tokens, codes, verifiers or bodies (the
optional request log is `METHOD path status`).

## Run

```bash
pnpm nano:dev-server -- --port 8787 --plan paid --credits 500
# or: node tools/nano-dev-server/server.mjs --port 8787 --plan free
```

Then start a debug build (or an `e2e-webview-automation` build) with
`PIUI_NANO_ISSUER=http://127.0.0.1:8787`. Release builds ignore that variable.

| Flag | Default | Meaning |
|---|---|---|
| `--port N` | `8787` | Listening port (`0` picks a free one). |
| `--plan free\|paid` | `free` | `free`: only the Free mode is entitled, no dictation. `paid`: all four modes, dictation, 18250 credits. |
| `--credits N` | plan default | Credit balance. A paid plan at `0` locks `auto`, `fast`, `smart` with `lockedReason: "credits"`. |
| `--access-ttl SECONDS` | `600` | Access-token lifetime (fractions allowed; for refresh tests). |
| `--scenario NAME` | `default` | `client-too-old`: `meta.minClientVersion` is `99.0.0`, so every authenticated API call answers 426. `upstream-down`: the gateway and the remote link answer 503. `remote-off`: `meta.capabilities.remoteAccess` is `false` and the remote endpoints answer 403 `feature_not_in_plan`. |
| `--stream-delay MS` | `0` | Delay between streamed chunks (for cancellation and concurrency tests). |
| `--remote-ui DIR` | none | Serve `DIR` read-only under `/remote/` (see Remote access). |
| `--execution-hosts` | off | Switch on the opaque execution-host relay (see Execution hosts). Off, as in the contract: `meta.capabilities.executionHosts` is `false`, the role scopes are refused and `hosts*` answers 403. |

From code:

```js
import { startNanoDevServer } from './tools/nano-dev-server/server.mjs';
const server = await startNanoDevServer({ port: 0, plan: 'paid', credits: 100 });
// server.origin, server.port, server.getCredits(), server.setCredits(n), server.setPlan(p),
// server.removeWorkspace(id), server.close()
// more options: remoteUiDir, pingIntervalMs (25000), pongTimeoutMs (20000), executionHosts (false)
```

## What it implements

- OAuth: `/.well-known/oauth-authorization-server`, `GET|POST /connect/authorize`
  (consent page with Approve and Deny), `POST /connect/token`
  (`authorization_code` with PKCE S256 and one-time codes bound to the redirect
  URI; `refresh_token` with rotation and reuse detection that revokes the whole
  device family), `POST /connect/revoke`. The only redirect URI accepted is
  `http://127.0.0.1:<port>/callback`; the redirect carries `code`, `state` and
  `iss`; a denial carries `error=access_denied`.
- `/api/desktop/v1`: `meta` (no auth), `me`, `devices`, `DELETE devices/{id}`,
  `workspaces/{id}/entitlements`, `usage`, `media/dictation` (one multipart or
  raw audio body up to the plan limit, answers the fixture text),
  `cloud/launch` (a one-time URL of its own `/cloud` page), and the gateway
  `gateway/v1/chat/completions` (JSON or SSE with a final usage chunk and
  `[DONE]`) and `gateway/v1/models`.
- Every authenticated call is checked in this order: bearer (`401`), the client
  version, the scopes. `X-Nano-Client: nano-desktop/<semver>` must not be older
  than `meta.minClientVersion` (`0.3.0`; semver precedence, so a pre-release is
  older): an older version, a missing header and a header that does not parse
  all answer `426 client_too_old`. `meta`, the OAuth endpoints and revocation
  skip this check. The token carries the scopes granted at consent: every
  endpoint needs `nano.desktop`, and `me` also needs `profile`; otherwise
  `403 scope_missing`, before anything is spent.
- A cloud launch code is bound to the device family and the workspace that asked
  for it: it stops working once the device is signed out or the workspace is
  gone.
- Gateway replies are `Synthetic Nano reply (<mode>): <echo of the last user
  message>`. Credits cost 0 (`free`), 1 (`fast`), 2 (`auto`), 8 (`smart`) per
  request; a locked mode answers 403 `mode_not_in_plan`, a lack of credits 402
  `credits_exhausted`, more than the plan's concurrent requests per device 429
  `rate_limited`.
- Access tokens are random and live ten minutes. Workspaces `ws_synthetic01`
  and `ws_synthetic02` exist; anything else is 404 `workspace_not_found`.

## Remote access (ADR-062)

A synthetic relay of the `nano-remote.v1` protocol
(`docs/NANO_DESKTOP_API.md` section 4.9, `contracts/nano-remote-v1.ts`), so the
desktop host and the remote shell can be exercised without the real service.
`meta.capabilities.remoteAccess` is `true` (`false` in the `remote-off`
scenario). The relay never inspects `d`; it only checks that it is an object
and writes it back as compact JSON.

- `GET /api/desktop/v1/remote/link`, a WebSocket upgrade with the subprotocol
  `nano-remote.v1`: bearer (`401`), client version (`426`), scope (`403`), the
  scenario checks, then the handshake (`400` when malformed or the subprotocol
  is missing). The first frame is `hello`. One link per device: a newer link
  replaces the older one, which closes `4409`. Signing the device out
  (`DELETE /devices/{id}`, a reused refresh token) closes the link and its
  browsers `4401`. Frames above 262144 bytes close `1009`; a server ping every
  25 s with a 20 s answer window (`4408`). Unknown `t`, invalid JSON, a binary
  frame or an unknown `drop` reason close `4400`. A `drop` closes that browser
  `4403` with the reason.
- `GET /api/hermes/remote/devices/{deviceId}/socket`, the browser side. It has
  **no cookie session**: any local client may connect, so this is a development
  stand-in and not a security reference. An `Origin`, when present, must equal
  the server's origin; `Sec-Fetch-Site: cross-site` is refused. A device with no
  link closes `4404`; a third browser on a device, or a fifth for the user,
  closes `4429`, as do more than 600 messages a minute. The first frame is
  `ready`; the device sees `viewer-open` and `viewer-close`.
- `GET /api/hermes/remote/devices` lists the active devices with `online`.
- `--remote-ui DIR` serves `DIR` read-only under `/remote/` (correct MIME types,
  no directory traversal, no symlink escape, `GET` and `HEAD` only), and
  `GET /remote-lab` is a script-free page listing the linked devices with links
  to `/remote/index.html#device=<id>&lang=en&theme=system`.

Not emulated: per-user connection limits beyond the four above, a cookie
session, `Origin` allowlists beyond the server's own, and the 30 s device
re-check (revocation is immediate here).

## Execution hosts (ADR-080)

With `--execution-hosts` (`executionHosts: true`) the server implements
`contracts/nano-hosts-v1.ts`: discovery, enrollment, one SSE stream per device
and the frames POST, so two Desktops, or a headless Linux host and a Desktop,
can find each other through a debug loopback issuer
(`PIUI_NANO_ISSUER=http://127.0.0.1:<port>`). The routes and rules are a port
of `NanoDesktopHostsController` and `NanoDesktopHostRelay` of the Nano server;
`hosts.mjs` holds the wire checks and the relay, `server.mjs` the HTTP.

- `meta.capabilities.executionHosts` is `true`; `scopes_supported` and the
  authorize page add `nano.desktop.host` and `nano.desktop.control`, grantable
  only together with `nano.desktop`. An empty scope request still means the four
  default scopes.
- Host role (`nano.desktop` + `nano.desktop.host`): `PUT|DELETE hosts/self`,
  `PUT|DELETE hosts/self/grants/{grantId}`. A new identity key deletes the host's
  grants. A grant needs an active controller of the same account whose token
  holds the control scope (else 404 `grant_not_found`); the same grant for the
  same controller is idempotent, anything else clashing is 409.
- Controller role (`nano.desktop` + `nano.desktop.control`): `GET hosts`,
  `DELETE hosts/{hostId}/grants/{grantId}`, `POST hosts/channels`. A `pairing`
  channel takes no grant; a `grant` channel needs this host's grant for exactly
  this controller. Both sides must hold a live stream of the right role, else
  409 `peer_offline`; a host that is not in the caller's account, or is the
  caller itself, is 404 `host_not_found`.
- Either role: `GET hosts/stream` (SSE, `ready` first, `: keepalive` every
  `pingIntervalMs`), `POST hosts/channels/{id}/frames`,
  `DELETE hosts/channels/{id}`. Frames must be the exact next numbers of the
  sender's direction from 1, canonical unpadded base64url, one POST in flight per
  direction. A refused frame, a malformed body from a party, a replaced or lost
  stream, a revoked device or grant, or a host key change closes the channel and
  both streams get `channel-closed`. A non-party never closes it. The answer to
  a frames POST comes after the peer's stream took the bytes (no queue).
- One stream per device: a newer one replaces the older. A stream also ends with
  its access token, and with a signed-out device (`DELETE devices/{id}`, a
  revoked or reused refresh token).
- Bodies are JSON objects of at most 2 MiB (413 `payload_too_large`, and the
  HTTP/1 connection closes). `data` is never parsed or logged.
- Device ids are now the canonical `dev_<22 base64url characters>` (16 random
  bytes), so `hst_` host ids derive from them and pass the Desktop's id parsers.

Boundaries. Synthetic evidence for the dev relay only; a transfer between two
real Desktops needs its own end-to-end run. Bearer tokens only: there is no
DPoP and no sender-constrained token, because neither the contract nor the Nano
server defines one. One process, no persistence, no relay rate limit (the
contract leaves it to a measured value). The dev server has one account:
`synthetic_account=usr_<id>` on the authorize URL (development only, never sent
by the Desktop) signs a device in to another one, which is how the tests prove
the relay never crosses accounts; `GET me` still answers the fixture user. A
wrong method on a known path is 404, not 405. Not emulated: the 30 s device
re-check (revocation is immediate), the database transaction of directory
changes, and cross-backend coordination.

State lives in memory and resets on restart. The server is not a security
reference: it has no rate limits per IP, no consent hardening beyond a random
transaction id and no persistence.

## Test

```bash
pnpm nano:dev-server:test    # node --test tools/nano-dev-server/server.test.mjs
node --test tools/nano-dev-server/hosts.test.mjs    # the execution-host relay
```

`pnpm nano:dev-server:test` runs only `server.test.mjs`; run the relay file
alongside it.
