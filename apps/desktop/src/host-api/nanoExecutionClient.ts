import {
  NANO_EXECUTION_BACKGROUND_EVENT,
  NANO_EXECUTION_PAIRING_EVENT,
  NANO_EXECUTION_INCOMING_EVENT,
  type NanoBackgroundReceiveV1,
  type NanoBackgroundReceivedV1,
  type NanoExecutionDeviceV1,
  type NanoExecutionErrorV2,
  type NanoExecutionIncomingDecisionV1,
  type NanoExecutionIncomingPromptV1,
  type NanoExecutionPairingPromptV1,
  type NanoExecutionRecoveryV1,
  type NanoMoveWorkOutcomeV1,
  type NanoMoveWorkRequestV1,
  type NanoTransferNativeProviderV1,
} from '../../../../contracts/nano-execution-ui-v1';
import { decodeNanoAccountStatus, NanoAccountOperationError, type NanoAccountStatusV1 } from './nanoAccountClient';
import { hostInvoke, hostListen } from './transport';

/** English source copy for each connected-work failure that has a specific instruction. */
export const NANO_EXECUTION_ERROR_COPY: Readonly<Partial<Record<NanoExecutionErrorV2, string>>> = {
  'safe-mode': 'Safe mode is on: Nano is not available.',
  'sign-in-required': 'Sign in for connected work to continue.',
  unpaired: 'Pair this device again to continue.',
  busy: 'Wait for the current Nano turn to finish, then retry.',
  'git-state': 'This project has a Git operation or file path that Nano cannot move yet. Finish the operation or rename the file, then try again.',
  'unsupported-pair': 'This Fusion pair cannot move. Only a Nano lead with a Nano sidekick in the same folder, using models your account can use, can move together.',
  'peer-without-fusion': 'The other device cannot restore a Fusion pair yet. Update it, then try again. Nothing was stopped here.',
  'native-destination-unavailable': 'The destination could not verify a compatible native harness and its sign-in.',
};

export function nanoExecutionError(failure: unknown): NanoExecutionErrorV2 {
  switch (failure) {
    case 'safe-mode': case 'sign-in-required': case 'unpaired': case 'busy': case 'invalid': case 'git-state': case 'unsupported-pair': case 'peer-without-fusion': case 'native-destination-unavailable': return failure;
    default: return 'unavailable';
  }
}

export const nanoExecution = {
  devices: () => hostInvoke<NanoExecutionDeviceV1[]>('nano_execution_devices_v1'),
  /** Reads the local owner journal. This command makes no relay request. */
  recovery: (sessionId: string) =>
    hostInvoke<NanoExecutionRecoveryV1 | null>('nano_execution_recovery_v1', { sessionId }),
  pair: (target: string) => hostInvoke<void>('nano_execution_pair_v1', { target }),
  decide: (attemptId: string, accept: boolean) =>
    hostInvoke<void>('nano_execution_pair_decision_v1', { decision: { attemptId, accept } }),
  onPrompt: (handler: (prompt: NanoExecutionPairingPromptV1) => void) =>
    hostListen(NANO_EXECUTION_PAIRING_EVENT, handler),
  receive: () => hostInvoke<string | null>('nano_execution_receive_v1'),
  nativeSignIn: (provider: NanoTransferNativeProviderV1) =>
    hostInvoke<void>('nano_execution_native_sign_in_v1', { provider }),
  receiveReply: (attemptId: string, decision: NanoExecutionIncomingDecisionV1) =>
    hostInvoke<void>('nano_execution_receive_reply_v1', { reply: { attemptId, decision } }),
  onIncoming: (handler: (prompt: NanoExecutionIncomingPromptV1) => void) =>
    hostListen(NANO_EXECUTION_INCOMING_EVENT, handler),
  move: (request: NanoMoveWorkRequestV1) =>
    hostInvoke<NanoMoveWorkOutcomeV1>('nano_execution_move_v2', { request }),
  /** Reads the local switch. This command makes no relay request. */
  background: () => hostInvoke<NanoBackgroundReceiveV1>('nano_execution_background_v1'),
  /** `language` only chooses the wording of the host's native question. */
  setBackground: (enabled: boolean, language: 'en' | 'ru') =>
    hostInvoke<NanoBackgroundReceiveV1>('nano_execution_background_set_v1', { request: { enabled, language } }),
  onBackgroundReceived: (handler: (received: NanoBackgroundReceivedV1) => void) =>
    hostListen(NANO_EXECUTION_BACKGROUND_EVENT, handler),
  cancelCheckpoint: (sessionId: string) =>
    hostInvoke<boolean>('nano_execution_cancel_checkpoint_v1', { sessionId }),
  async signIn(): Promise<NanoAccountStatusV1> {
    try {
      const status = decodeNanoAccountStatus(await hostInvoke<unknown>('nano_execution_sign_in_v1'));
      if (!status) throw new NanoAccountOperationError('unknown');
      return status;
    } catch (failure) {
      if (failure instanceof NanoAccountOperationError) throw failure;
      const code = nanoExecutionError(failure);
      if (code === 'unavailable' || code === 'unpaired' || code === 'git-state' || code === 'unsupported-pair' || code === 'peer-without-fusion' || code === 'native-destination-unavailable') {
        throw new NanoAccountOperationError('feature-unavailable', 'Connected work is unavailable on this Nano server.');
      }
      throw new NanoAccountOperationError(code);
    }
  },
};
