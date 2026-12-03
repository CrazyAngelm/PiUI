export const NATIVE_SESSION_PROVIDERS = ['claudeCode', 'codex', 'antigravity'] as const;
export type NativeSessionProvider = (typeof NATIVE_SESSION_PROVIDERS)[number];
export type NativeSessionSource = 'cli' | 'desktop' | 'sharedLocal';

export interface NativeSessionScopeV1 {
  projectId: string;
  provider: NativeSessionProvider;
}

/** An opaque host-issued selection. The native ID and store remain host-owned. */
export interface NativeSessionChoiceV1 {
  candidate: string;
  title?: string;
  updatedAt?: string;
  source: NativeSessionSource;
  worktree?: string;
}

export interface NativeSessionListV1 {
  protocol: 1;
  sessions: NativeSessionChoiceV1[];
  sourceIssues?: NativeSessionSourceIssueV1[];
}

export interface NativeSessionSourceIssueV1 {
  source: 'cli' | 'desktop';
  message: string;
}

export interface BindNativeSessionV1 extends NativeSessionScopeV1 {
  candidate: string;
}

export interface NativeSessionBindingV1 {
  protocol: 1;
  sessionId: string;
  created: boolean;
}
