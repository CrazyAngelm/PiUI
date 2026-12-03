import {
  NANO_EXECUTION_PAIRING_EVENT,
  NANO_EXECUTION_INCOMING_EVENT,
  type NanoExecutionDeviceV1,
  type NanoExecutionIncomingDecisionV1,
  type NanoExecutionIncomingPromptV1,
  type NanoExecutionPairingPromptV1,
  type NanoExecutionRecoveryV1,
  type NanoMoveWorkRequestV1,
} from '../../../../../contracts/nano-execution-ui-v1';
import type { LabEventBus } from './labBus';
import type { LabClock } from './labClock';
import type { LabHandlers } from './labHandlers';
import { arrayOf, boolean, decodeArgument, object, option, string, tagged } from './labSchema';
import { labUuid } from './labRandom';
import type { LabState } from './labState';
import type { LabNanoAccount } from './nanoAccountFake';

declare global {
  interface Window {
    __piuiLabNanoMoves?: NanoMoveWorkRequestV1[];
  }
}

export function createLabNanoExecution(state: LabState, account: LabNanoAccount, bus: LabEventBus, clock: LabClock, enabled: boolean): LabHandlers {
  const devices: NanoExecutionDeviceV1[] = [
    { id: 'hst_lab_linux', name: 'Linux server', online: true, paired: false, grant: null },
    { id: 'hst_lab_desktop', name: 'Desktop PC', online: true, paired: true, grant: 'hgr_lab_desktop' },
    { id: 'hst_lab_offline', name: 'Travel laptop', online: false, paired: false, grant: null },
  ];
  const moves: NanoMoveWorkRequestV1[] = [];
  const recovery = new Map<string, NanoExecutionRecoveryV1>();
  if (enabled && typeof window !== 'undefined') window.__piuiLabNanoMoves = moves;
  // Opt-in background receiving: off until the person switches it on, kept without any network.
  let background = false;
  let attempt: { id: string; confirmed: boolean; answer(accept: boolean): void } | undefined;
  let sequence = 0;
  let receiver: { id: string; receive(sessionId: string | null): void } | undefined;
  const projectPath = 'D:/lab/received/nano-work';
  const workspaceId = labUuid('nano-received-project');
  const sessionId = labUuid('nano-received-chat');
  function requireAvailable(): void {
    if (state.safeMode) throw 'safe-mode';
    if (!enabled) throw 'unavailable';
  }
  function requireSignedIn(): void {
    requireAvailable();
    if (account.status().state !== 'signed-in') throw 'sign-in-required';
  }
  function prompt(payload: NanoExecutionPairingPromptV1): void {
    bus.emit(NANO_EXECUTION_PAIRING_EVENT, payload);
  }
  function incoming(payload: NanoExecutionIncomingPromptV1): void {
    bus.emit(NANO_EXECUTION_INCOMING_EVENT, payload);
  }
  const moveWork: LabHandlers[string] = (args) => {
    requireSignedIn();
    const request = decodeArgument<NanoMoveWorkRequestV1>(args, 'request', object({ sessionId: string, target: string, grant: string, attachmentIds: arrayOf(string) }));
    const harness = state.sessions.get(request.sessionId)?.harness;
    if (harness !== 'nano' && harness !== 'codex' && harness !== 'claude-code' && harness !== 'acp:antigravity') throw 'invalid';
    if (!devices.some((row) => row.id === request.target && row.online && row.grant === request.grant)) throw 'unpaired';
    const previous = recovery.get(request.sessionId);
    if (previous && (previous.target !== request.target || previous.grant !== request.grant)) throw 'unpaired';
    moves.push(request);
    const outcome = previous ? 'moved' : 'waiting-for-activation';
    recovery.set(request.sessionId, { state: outcome, target: request.target, grant: request.grant });
    return outcome;
  };
  return {
    nano_execution_sign_in_v1: (args) => {
      requireAvailable();
      return account.handlers.nano_account_sign_in_v1?.(args);
    },
    nano_execution_native_sign_in_v1: (args) => {
      requireAvailable();
      const provider = decodeArgument<string>(args, 'provider', string);
      if (provider !== 'codex' && provider !== 'antigravity') throw 'invalid';
    },
    nano_execution_devices_v1: () => { requireSignedIn(); return devices; },
    nano_execution_recovery_v1: (args) => {
      requireAvailable();
      const sessionId = decodeArgument<string>(args, 'sessionId', string);
      return recovery.get(sessionId) ?? null;
    },
    nano_execution_pair_v1: async (args) => {
      requireSignedIn();
      const target = decodeArgument<string>(args, 'target', string);
      const index = devices.findIndex((row) => row.id === target && row.online && !row.paired);
      if (index < 0) throw 'unavailable';
      if (attempt) throw 'busy';
      const id = `lab-attempt-${++sequence}`;
      const accepted = new Promise<boolean>((answer) => { attempt = { id, confirmed: false, answer }; });
      prompt({ type: 'code', attemptId: id, code: '1234 5678 9012' });
      const cancelTimer = clock.after(600, () => {
        if (attempt?.id !== id) return;
        attempt.confirmed = true;
        prompt({ type: 'confirm', attemptId: id, fingerprint: '0123456789abcdef'.repeat(4) });
      });
      try {
        if (!(await accepted)) throw 'unavailable';
        devices[index] = { ...devices[index]!, paired: true, grant: 'hgr_lab_linux' };
      } finally {
        cancelTimer();
        attempt = undefined;
      }
    },
    nano_execution_pair_decision_v1: (args) => {
      requireSignedIn();
      const decision = decodeArgument<{ attemptId: string; accept: boolean }>(args, 'decision', object({ attemptId: string, accept: boolean }));
      if (attempt?.id !== decision.attemptId || (decision.accept && !attempt.confirmed)) throw 'invalid';
      attempt.answer(decision.accept);
    },
    nano_execution_background_v1: () => {
      if (!enabled) throw 'unavailable';
      return { enabled: background };
    },
    nano_execution_background_set_v1: (args) => {
      requireAvailable();
      const request = decodeArgument<{ enabled: boolean; language: string | null }>(args, 'request', object({ enabled: boolean, language: option(string) }));
      background = request.enabled;
      return { enabled: background };
    },
    nano_execution_receive_v1: async () => {
      requireSignedIn();
      if (receiver) throw 'busy';
      const id = `lab-receiver-${++sequence}`;
      const result = new Promise<string | null>((receive) => { receiver = { id, receive }; });
      incoming({ type: 'listening', attemptId: id });
      const stop = clock.after(100, () => incoming({ type: 'pair-code', attemptId: id }));
      try { return await result; }
      finally { stop(); receiver = undefined; }
    },
    nano_execution_receive_reply_v1: (args) => {
      requireSignedIn();
      const { attemptId, decision } = decodeArgument<{ attemptId: string; decision: NanoExecutionIncomingDecisionV1 }>(args, 'reply', object({
        attemptId: string, decision: tagged('type', { stop: {}, 'pair-code': { code: string }, confirm: { promptId: string, accept: boolean } }),
      }));
      if (receiver?.id !== attemptId) throw 'invalid';
      if (decision.type === 'stop' || (decision.type === 'confirm' && !decision.accept)) {
        receiver.receive(null);
      } else if (decision.type === 'pair-code') {
        if (decision.code !== '1234 5678 9012') { incoming({ type: 'pair-code', attemptId }); return; }
        incoming({ type: 'pair-matched', attemptId });
        clock.after(400, () => {
          if (receiver?.id === attemptId) incoming({ type: 'admit', attemptId, promptId: 'lab-admit', transferId: 'lab-transfer' });
        });
      } else if (decision.promptId === 'lab-admit') {
        if (!state.projects.some((project) => project.id === workspaceId)) {
          state.projects.push({ id: workspaceId, name: 'Received Nano work', displayPath: projectPath, agentKind: 'pi', trustState: 'restricted', pinned: false, missing: false, personal: false });
        }
        incoming({ type: 'trust-project', attemptId, promptId: 'lab-trust', workspaceId, projectPath });
      } else if (decision.promptId === 'lab-trust') {
        if (!state.projects.some((project) => project.id === workspaceId && project.trustState === 'trusted')) throw 'invalid';
        const source = [...state.sessions.values()].find((record) => record.harness === 'nano');
        if (!source) throw 'invalid';
        state.sessions.set(sessionId, { ...structuredClone(source), id: sessionId, workspaceId, title: 'Received Nano work' });
        receiver.receive(sessionId);
      }
    },
    nano_execution_move_v1: moveWork,
    nano_execution_move_v2: moveWork,
    nano_execution_cancel_checkpoint_v1: () => false,
  };
}
