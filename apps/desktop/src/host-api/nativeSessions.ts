import type {
  BindNativeSessionV1,
  NativeSessionBindingV1,
  NativeSessionChoiceV1,
  NativeSessionListV1,
  NativeSessionScopeV1,
  NativeSessionSourceIssueV1,
} from '../../../../contracts/workspace-native-sessions-v1';
import { isRecord, SessionToolError, sessionToolError } from './sessionToolErrors';
import { hostInvoke } from './transport';

function optionalString(value: unknown): boolean {
  return value === undefined || typeof value === 'string';
}

function isChoice(value: unknown): value is NativeSessionChoiceV1 {
  return isRecord(value) && typeof value.candidate === 'string' && value.candidate.length > 0
    && (value.source === 'cli' || value.source === 'desktop' || value.source === 'sharedLocal')
    && optionalString(value.title) && optionalString(value.updatedAt) && optionalString(value.worktree);
}

function isSourceIssue(value: unknown): value is NativeSessionSourceIssueV1 {
  return isRecord(value) && (value.source === 'cli' || value.source === 'desktop')
    && typeof value.message === 'string' && value.message.length > 0;
}

async function invoke(command: string, request: NativeSessionScopeV1 | BindNativeSessionV1): Promise<Record<string, unknown>> {
  let result: unknown;
  try { result = await hostInvoke<unknown>(command, { request }); }
  catch (error) { throw sessionToolError(error); }
  if (isRecord(result) && result.protocol === 1) return result;
  throw new SessionToolError('unknown', 'The operation could not be completed.');
}

export const nativeSessionsHost = {
  async list(request: NativeSessionScopeV1): Promise<NativeSessionListV1> {
    const result = await invoke('workspace_native_sessions_v1', request);
    const issues = result.sourceIssues;
    if (Array.isArray(result.sessions) && result.sessions.every(isChoice)
      && (issues === undefined || (Array.isArray(issues) && issues.every(isSourceIssue)))) {
      return { protocol: 1, sessions: result.sessions, ...(issues === undefined ? {} : { sourceIssues: issues }) };
    }
    throw new SessionToolError('unknown', 'The operation could not be completed.');
  },
  async bind(request: BindNativeSessionV1): Promise<NativeSessionBindingV1> {
    const result = await invoke('workspace_bind_native_session_v1', request);
    if (typeof result.sessionId === 'string' && result.sessionId && typeof result.created === 'boolean') {
      return { protocol: 1, sessionId: result.sessionId, created: result.created };
    }
    throw new SessionToolError('unknown', 'The operation could not be completed.');
  },
};
