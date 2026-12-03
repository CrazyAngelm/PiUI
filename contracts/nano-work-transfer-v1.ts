/**
 * Exact work handover inside a pinned grant channel of nano-host/1.
 * The outer broker sees opaque TLS frames. Relay consent alone does not
 * authorize incoming workspace files or a new native process.
 */
export interface NanoWorkHandoverV1 {
  readonly id: string; // Canonical RFC 9562 v4 UUID.
  readonly workId: { readonly origin: string; readonly nonce: string };
  readonly generation: string; // Canonical base-10 u64, without leading zeroes.
  readonly source: string; // Ed25519 DER SPKI as unpadded base64url.
  readonly target: string;
  readonly manifestSha256: readonly number[]; // Exactly 32 unsigned bytes.
}

export interface NanoSignedWorkHandoverV1 {
  readonly handover: NanoWorkHandoverV1;
  readonly signature: string;
}

/**
 * Checkpoint manifest versions a receiver restores. A pair source asks first,
 * on the very channel it will offer on and before it seals, so an unsupported
 * peer is rejected while the work is still running. A receiver that predates
 * the request cannot decode it and closes the channel: the source treats that
 * as unsupported. The proof belongs to that channel only; a new channel needs
 * its own, and `channel` echoes the relay channel ID of the probed channel.
 */
export interface NanoWorkCapabilitiesV1 {
  /** Strictly ascending, and always containing 1 and 2. 3 means "Nano Fusion pair". */
  readonly versions: readonly number[];
}

export type NanoNativeHistoryFormatV1 =
  | 'codex-rollout-v1'
  | 'claude-transcript-v1'
  | 'antigravity-conversation-v1';

export interface NanoNativeWorkRouteV1 {
  readonly format: NanoNativeHistoryFormatV1;
  readonly permissionMode: NanoWorkPermissionModeV1 | 'workspace-write';
}

/** Object digests use lowercase hex. Chunk and manifest bytes use base64url. */
export type NanoWorkTransferMessageV1 =
  | { readonly type: 'capability-request'; readonly channel: string }
  | ({ readonly type: 'capabilities'; readonly channel: string } & NanoWorkCapabilitiesV1)
  | {
      readonly type: 'native-capability-request';
      readonly channel: string;
      readonly route: NanoNativeWorkRouteV1;
    }
  | {
      readonly type: 'native-capability';
      readonly channel: string;
      readonly route: NanoNativeWorkRouteV1;
      readonly accepted: boolean;
    }
  | {
      readonly type: 'offer';
      readonly offer: NanoWorkHandoverV1;
    }
  | { readonly type: 'lineage'; readonly release: NanoSignedWorkHandoverV1 }
  | { readonly type: 'admitted'; readonly id: string }
  | { readonly type: 'manifest'; readonly data: string; readonly last: boolean }
  | { readonly type: 'needs'; readonly objects: readonly string[]; readonly last: boolean }
  | { readonly type: 'chunk'; readonly sha256: string; readonly data: string }
  | { readonly type: 'ready'; readonly ready: NanoSignedWorkHandoverV1 }
  | { readonly type: 'released'; readonly release: NanoSignedWorkHandoverV1 }
  | { readonly type: 'active'; readonly id: string }
  | { readonly type: 'cancelled'; readonly cancellation: NanoSignedWorkHandoverV1 }
  | { readonly type: 'cancel-acknowledged'; readonly id: string };

export interface NanoCheckpointObjectV1 {
  readonly sha256: string;
  readonly size: number; // Exact nonnegative JavaScript safe integer.
}

/**
 * Permission mode the receiving host grants the transferred work. It is read
 * only from the manifest whose SHA-256 the signed handover commits to, never
 * from a form field or an unchecked receipt.
 */
export type NanoWorkPermissionModeV1 = 'read-only' | 'native' | 'full-access';

interface NanoWorkCheckpointBodyV1 {
  readonly nativeId: string;
  readonly checkpoint: NanoCheckpointObjectV1;
  readonly files: readonly (NanoCheckpointObjectV1 & {
    readonly path: string;
    readonly executable?: boolean;
  })[];
  readonly attachments: readonly (NanoCheckpointObjectV1 & {
    readonly id: string;
    readonly path: string;
  })[];
  readonly git?: {
    readonly head: string;
    readonly branch: string | null; // Full refs/heads name, or detached.
    readonly bundle: NanoCheckpointObjectV1;
    readonly indexPatch: NanoCheckpointObjectV1 | null;
    readonly indexSha256: string; // SHA-256 of exact `git ls-files --stage -z` output.
  };
}

/**
 * Legacy manifest. It has no `permissionMode` key (one is rejected) and every
 * receiver admits it as `read-only`.
 */
export interface NanoWorkCheckpointManifestV1 extends NanoWorkCheckpointBodyV1 {
  readonly version: 1;
}

/** Version 2 names exactly one valid mode. A missing or unknown mode is rejected. */
export interface NanoWorkCheckpointManifestV2 extends NanoWorkCheckpointBodyV1 {
  readonly version: 2;
  readonly permissionMode: NanoWorkPermissionModeV1;
}

export type NanoWorkCheckpointManifest =
  | NanoWorkCheckpointManifestV1
  | NanoWorkCheckpointManifestV2
  | NanoWorkCheckpointManifestV3
  | NanoWorkCheckpointManifestV4;

/** One native Nano history, restored as a second session of the same work item. */
export interface NanoFusionSidekickV1 {
  readonly sessionId: string; // Opaque, [A-Za-z0-9] at both ends, `._-` inside.
  readonly nativeId: string; // Differs from the lead's `nativeId`.
  readonly checkpoint: NanoCheckpointObjectV1; // The sidekick's native history.
  /** Signed here; a receiving form can never raise it. */
  readonly permissionMode: NanoWorkPermissionModeV1;
}

/**
 * Exactly one active Nano Fusion pair. It adds objects to the one handover; it
 * is never a second transfer, WorkId, generation or worktree.
 */
export interface NanoFusionCheckpointV1 {
  readonly protocol: 1;
  /** The exact journal bytes, hashed and restored without interpretation. */
  readonly journal: NanoCheckpointObjectV1;
  /** An explicit `null`, never an absent key, when the pair has no sidekick yet. */
  readonly sidekick: NanoFusionSidekickV1 | null;
}

/**
 * Version 3 is every version 2 field plus `fusion`. It is accepted only by a
 * receiver that advertised version 3, and every object, key and path is
 * validated strictly: an unknown, missing or repeated key refuses the manifest.
 */
export interface NanoWorkCheckpointManifestV3 extends NanoWorkCheckpointBodyV1 {
  readonly version: 3;
  readonly permissionMode: NanoWorkPermissionModeV1;
  readonly fusion: NanoFusionCheckpointV1;
}

/**
 * A native history stays with its provider and retains the native session ID.
 * The receiving host must accept the exact route on the same pinned channel
 * before the source offers this manifest.
 */
export interface NanoWorkCheckpointManifestV4 extends NanoWorkCheckpointBodyV1 {
  readonly version: 4;
  readonly permissionMode: NanoNativeWorkRouteV1['permissionMode'];
  readonly native: {
    readonly format: NanoNativeHistoryFormatV1;
    readonly version: string; // Producer's installed executable version.
    readonly rolloutFileName?: string; // Original Codex name, required for its native lookup.
  };
}

/**
 * What `nano-harness transfer prepare` prints for a version 3 manifest, next to
 * the version 2 fields. Version 1 and 2 receipts never carry `fusion`. Paths sit
 * under `<stage>/fusion`: the journal at `journal.jsonl`, the sidekick native
 * history in `sidekick-sessions/`, apart from the lead's `sessions/`. Neither
 * session is started by preparing.
 */
export interface NanoPreparedFusionV1 {
  readonly journalPath: string;
  readonly sidekick: {
    readonly sessionId: string;
    readonly nativeId: string;
    readonly permissionMode: NanoWorkPermissionModeV1;
    readonly nativePath: string;
  } | null;
}
