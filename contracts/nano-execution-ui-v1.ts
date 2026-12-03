/** Local main-window IPC. These commands are excluded from Nano Web remote dispatch. */
export const NANO_EXECUTION_PAIRING_EVENT = 'piui://nano-execution-pairing-v1';
export const NANO_EXECUTION_INCOMING_EVENT = 'piui://nano-execution-incoming-v1';
export const NANO_EXECUTION_BACKGROUND_EVENT = 'piui://nano-execution-background-v1';

/**
 * Opt-in background receiving of work from an already paired device. Local to
 * the main window; never part of Nano Web remote dispatch. The host reads and
 * writes this switch without any network request, never listens in safe mode
 * or while signed out, and switching it off forgets every saved decision.
 */
export interface NanoBackgroundReceiveV1 {
  readonly enabled: boolean;
}

/** Sent after work was received and resumed here without the Receive work dialog. */
export interface NanoBackgroundReceivedV1 {
  readonly sessionId: string;
}

export interface NanoExecutionDeviceV1 {
  readonly id: string;
  readonly name: string;
  readonly online: boolean;
  readonly paired: boolean;
  readonly grant: string | null;
}

export type NanoExecutionPairingPromptV1 =
  | { readonly type: 'code'; readonly attemptId: string; readonly code: string }
  | { readonly type: 'confirm'; readonly attemptId: string; readonly fingerprint: string };

export interface NanoMoveWorkRequestV1 {
  readonly sessionId: string;
  readonly target: string;
  readonly grant: string;
  readonly attachmentIds: readonly string[];
}

export type NanoMoveWorkOutcomeV1 = 'moved' | 'still-on-this-device' | 'waiting-for-activation';

export interface NanoExecutionRecoveryV1 {
  readonly state: Exclude<NanoMoveWorkOutcomeV1, 'still-on-this-device'>;
  readonly target: string | null;
  readonly grant: string | null;
}

/**
 * `git-state`: the project has a Git operation in progress or a file path that cannot be moved yet.
 * `unsupported-pair`: a Fusion chat whose pair cannot move (not a Nano lead with a Nano sidekick in one folder, or a model this account may not use).
 * `peer-without-fusion`: the destination device is an older build that cannot restore a Fusion pair; nothing was stopped here.
 */
export type NanoExecutionErrorV1 =
  | 'safe-mode' | 'sign-in-required' | 'unavailable' | 'unpaired' | 'busy' | 'invalid' | 'git-state'
  | 'unsupported-pair' | 'peer-without-fusion';

/** The v2 move command retains the v1 request and adds a native preflight error. */
export type NanoExecutionErrorV2 = NanoExecutionErrorV1 | 'native-destination-unavailable';

export type NanoTransferNativeProviderV1 = 'codex' | 'antigravity';

export type NanoExecutionIncomingPromptV1 =
  | { readonly type: 'listening' | 'pair-code' | 'pair-matched'; readonly attemptId: string }
  | { readonly type: 'admit'; readonly attemptId: string; readonly promptId: string; readonly transferId: string }
  | { readonly type: 'trust-project'; readonly attemptId: string; readonly promptId: string; readonly workspaceId: string; readonly projectPath: string; /** The work is a Fusion pair: a lead and its sidekick, both stopped until the person resumes the pair here. */ readonly pair?: boolean };

export type NanoExecutionIncomingDecisionV1 =
  | { readonly type: 'stop' }
  | { readonly type: 'pair-code'; readonly code: string }
  | { readonly type: 'confirm'; readonly promptId: string; readonly accept: boolean };
