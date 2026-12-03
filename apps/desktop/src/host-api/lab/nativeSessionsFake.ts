import {
  NATIVE_SESSION_PROVIDERS, type BindNativeSessionV1, type NativeSessionBindingV1,
  type NativeSessionListV1, type NativeSessionScopeV1, type NativeSessionSource,
} from '../../../../../contracts/workspace-native-sessions-v1';
import type { LabHandlers } from './labHandlers';
import { decodeArgument, enumOf, object, string } from './labSchema';
import { newQueue, type LabState } from './labState';

const provider = enumOf(NATIVE_SESSION_PROVIDERS);
const scope = object({ projectId: string, provider });
const bind = object({ projectId: string, provider, candidate: string });
const names = { claudeCode: 'Claude Code', codex: 'Codex', antigravity: 'Antigravity' };
const harnesses = { claudeCode: 'claude-code', codex: 'codex', antigravity: 'acp:antigravity' } as const;

export function nativeSessionsHandlers(state: LabState): LabHandlers {
  const tickets = new Map<string, { request: NativeSessionScopeV1; source: NativeSessionSource }>();
  const bindings = new Map<string, string>();
  function authorize(request: NativeSessionScopeV1): void {
    if (state.safeMode) throw { code: 'SAFE_MODE', message: 'Only the workspace catalog is available in safe mode.', recoverable: true };
    const project = state.projects.find((row) => row.id === request.projectId);
    if (!project || project.personal || project.trustState !== 'trusted' || project.missing) {
      throw { code: 'NOT_FOUND', message: 'The workspace session was not found.', recoverable: true };
    }
  }
  return {
    workspace_native_sessions_v1: (args): NativeSessionListV1 => {
      const request = decodeArgument<NativeSessionScopeV1>(args, 'request', scope);
      authorize(request);
      const sources: NativeSessionSource[] = request.provider === 'claudeCode' ? ['sharedLocal'] : ['cli', 'desktop'];
      const sessions = sources.map((source, index) => {
        const candidate = state.ids.next('session');
        tickets.set(candidate, { request, source });
        return { candidate, title: `${names[request.provider]} saved session ${index + 1}`, source };
      });
      return { protocol: 1, sessions };
    },
    workspace_bind_native_session_v1: (args): NativeSessionBindingV1 => {
      const request = decodeArgument<BindNativeSessionV1>(args, 'request', bind);
      authorize(request);
      const ticket = tickets.get(request.candidate);
      if (!ticket || ticket.request.projectId !== request.projectId || ticket.request.provider !== request.provider) {
        throw { code: 'NATIVE_SESSION_STALE', message: 'This saved session has changed or is no longer available. Refresh the list and try again.', recoverable: true };
      }
      const binding = JSON.stringify([request.projectId, request.provider, ticket.source]);
      const existing = bindings.get(binding);
      if (existing && state.sessions.has(existing)) return { protocol: 1, sessionId: existing, created: false };
      const id = state.ids.next('session');
      const savedTitle = `${names[request.provider]} saved session ${ticket.source === 'desktop' ? 2 : 1}`;
      state.sessions.set(id, {
        id, workspaceId: request.projectId, harness: harnesses[request.provider], title: savedTitle,
        updatedAt: new Date().toISOString(), permissionMode: 'native', revision: 2,
        blocks: [{ id: `${id}-previous`, kind: 'user', label: 'You', status: 'complete', text: 'Message from the original session' }],
        usage: [], composer: newQueue(), turnSerial: 0,
      });
      bindings.set(binding, id);
      return { protocol: 1, sessionId: id, created: true };
    },
  };
}
