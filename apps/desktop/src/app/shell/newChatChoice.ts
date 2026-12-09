import type { HarnessKind, PermissionMode } from '../../../../../contracts/workspace-v15';

/**
 * Who handled the project's last new chat: a saved pipeline, or the harness
 * picked in the same choice (`pipeline` empty). It is remembered per project:
 * a pipeline belongs to the project it was saved in.
 */
export interface RememberedExecutor {
  /** Launch command id of the saved pipeline; empty when the harness answered directly. */
  pipeline: string;
  /**
   * The project's default chat pipeline when this was remembered ('' for none, absent when
   * it was not known). A different default now means the project's setting changed since:
   * the new default wins over this memory.
   */
  chatDefault?: string;
}

export const CHOICE_KEY = 'piui.shell.newchat.v1';
export const LAST_CHOICE_KEY = 'piui.shell.newchat.last.v1';

/** The stored choices; a missing, unreadable or malformed value (the storage is editable) counts as none. */
export function readChoices(storage: Pick<Storage, 'getItem'> | undefined = undefined): NewChatChoices {
  const read = (key: string): unknown => {
    try {
      return JSON.parse((storage ?? localStorage).getItem(key) ?? 'null');
    } catch {
      return null;
    }
  };
  const projects = read(CHOICE_KEY);
  const last = read(LAST_CHOICE_KEY);
  return {
    projects: projects && typeof projects === 'object' && !Array.isArray(projects) ? (projects as NewChatChoices['projects']) : {},
    ...(last && typeof last === 'object' && !Array.isArray(last) ? { last: last as NonNullable<NewChatChoices['last']> } : {}),
  };
}

/** What the new-chat composer remembers per project (local UI metadata). */
export interface NewChatChoice {
  harness?: HarnessKind;
  /** A fallback used on send before the person selected an agent or model. */
  automaticHarness?: boolean;
  modelKey?: string;
  thinkingLevel?: string;
  fast?: boolean;
  permissionMode?: PermissionMode;
  executor?: RememberedExecutor;
}

/** Remembered choices: one per project, and the latest one for a project that has none yet. */
export interface NewChatChoices {
  projects: Record<string, NewChatChoice>;
  last?: NewChatChoice;
}

/**
 * A project's own choice, else the latest one made in any project: a new project starts like
 * the last one, except for the executor, which is project-scoped.
 */
export function choiceFor(choices: NewChatChoices, workspaceId: string, preferNano = false): NewChatChoice | undefined {
  const own = choices.projects[workspaceId];
  // A signed-in account supplies the default for new projects. It also replaces
  // an automatic local fallback when account discovery finishes after startup.
  if (preferNano && !own) return undefined;
  if (preferNano && own?.automaticHarness && own.harness !== 'nano') {
    return { ...(own.executor ? { executor: own.executor } : {}), ...(own.permissionMode ? { permissionMode: own.permissionMode } : {}) };
  }
  if (own) return own;
  const last = choices.last;
  if (!last?.executor) return last;
  const { executor: _projectOnly, ...carried } = last;
  return carried;
}

/** The remembered executor of a choice; a malformed stored value (the storage is editable) counts as none. */
export function executorOf(choice: NewChatChoice | undefined): RememberedExecutor | undefined {
  const value: unknown = choice?.executor;
  if (!value || typeof value !== 'object') return undefined;
  const { pipeline, chatDefault } = value as Record<string, unknown>;
  if (typeof pipeline !== 'string') return undefined;
  return { pipeline, ...(typeof chatDefault === 'string' ? { chatDefault } : {}) };
}

export function withChoice(choices: NewChatChoices, workspaceId: string, choice: NewChatChoice): NewChatChoices {
  return { projects: { ...choices.projects, [workspaceId]: choice }, last: choice };
}

/**
 * The permission a chat started for this project gets: the one the person picked for new chats in
 * this very project, else the harness default. Never the rights of a pipeline step, and never
 * another project's pick (a continued run must not inherit Full access chosen elsewhere).
 */
export function newChatPermission(choices: NewChatChoices, workspaceId: string): PermissionMode {
  const value: unknown = choices.projects[workspaceId]?.permissionMode;
  return value === 'native' || value === 'read-only' || value === 'workspace-write' || value === 'full-access' ? value : 'native';
}

/** The composer's current picks. */
export interface NewChatSelection {
  harness: HarnessKind | '';
  modelKey: string;
  thinkingLevel: string;
  fast: boolean;
  permissionMode: PermissionMode;
}

/** Starts from the remembered choice, then the signed-in Nano default or another available harness. */
export function restoredSelection(
  choice: NewChatChoice | undefined,
  available: readonly HarnessKind[],
  preferNano: boolean | undefined = undefined,
): NewChatSelection {
  const remembered = choice?.harness && available.includes(choice.harness) ? choice.harness : undefined;
  const primary = preferNano && available.includes('nano') ? 'nano' :
    preferNano === false ? available.find((kind) => kind !== 'nano') : available[0];
  const harness = remembered ?? primary ?? '';
  // Model settings belong to the remembered harness only.
  const same = remembered !== undefined;
  return {
    harness,
    modelKey: same ? (choice?.modelKey ?? '') : '',
    thinkingLevel: same ? (choice?.thinkingLevel ?? '') : '',
    fast: same ? (choice?.fast ?? false) : false,
    permissionMode: choice?.permissionMode ?? 'native',
  };
}

/**
 * The picks after the harness catalog refreshed. The catalog refreshes on
 * every session change; the user's picks stay as long as the chosen harness
 * is still available. A harness that disappeared (or none chosen yet, before
 * the first catalog) falls back to the remembered choice, and so does a
 * fallback harness once the remembered one becomes available.
 */
export function reconcileSelection(
  current: NewChatSelection,
  available: readonly HarnessKind[],
  choice: NewChatChoice | undefined,
  preferNano: boolean | undefined = undefined,
): NewChatSelection {
  const restored = restoredSelection(choice, available, preferNano);
  if (current.harness && available.includes(current.harness)) {
    // The remembered harness was not available when the project was restored (an
    // agent still being checked at startup): it takes over once it is. Every pick
    // is remembered at once, so this never undoes one.
    if (choice?.harness && choice.harness !== current.harness && available.includes(choice.harness)) {
      return { ...restored, permissionMode: current.permissionMode };
    }
    if (!choice?.harness && restored.harness !== current.harness &&
        ((preferNano && restored.harness === 'nano') || (preferNano === false && current.harness === 'nano'))) {
      return restored;
    }
    return current;
  }
  return { ...restored, permissionMode: current.permissionMode };
}

/** What the composer knows when it decides how a new chat starts. */
export interface ExecutorFacts {
  /** Pipelines may be used here at all (a trusted project outside safe mode). */
  allowed: boolean;
  /** The project's default chat pipeline ('' for none); undefined until its library is read. */
  chatDefault: string | undefined;
  /** The library could not be read: the default is unknown and stays out of the decision. */
  libraryFailed: boolean;
  /** Whether the remembered pipeline still exists and takes a chat message; undefined while that is checked. */
  rememberedUsable: boolean | undefined;
}

/** `pipeline` is a launch command id, or empty for a direct chat. `ready: false` means "ask again when the facts change". */
export type StartingExecutor = { ready: false } | { ready: true; pipeline: string };

/**
 * How a new chat of a project starts: like its last chat, else through the project's default
 * chat pipeline, else directly. The memory gives way when the pipeline it names is gone or no
 * longer takes a message, and when the project's default changed after it was made. Without
 * the right to use pipelines everything is direct.
 */
export function startingExecutor(remembered: RememberedExecutor | undefined, facts: ExecutorFacts): StartingExecutor {
  if (!facts.allowed) return { ready: true, pipeline: '' };
  const defaultKnown = facts.chatDefault !== undefined;
  const libraryPending = !defaultKnown && !facts.libraryFailed;
  // Without a snapshot of the default the memory stands as it is; with one, the default must be known to compare.
  const comparable = remembered?.chatDefault !== undefined && defaultKnown;
  if (remembered && remembered.chatDefault !== undefined && libraryPending) return { ready: false };
  const current = remembered && (!comparable || remembered.chatDefault === facts.chatDefault) ? remembered : undefined;
  if (current) {
    if (!current.pipeline) return { ready: true, pipeline: '' };
    if (facts.rememberedUsable === undefined) return { ready: false };
    if (facts.rememberedUsable) return { ready: true, pipeline: current.pipeline };
  }
  if (libraryPending) return { ready: false };
  return { ready: true, pipeline: facts.chatDefault ?? '' };
}

/** What a remembered pipeline turned out to be when it was read again (null: it is gone or could not be read). */
export interface PipelineCandidate {
  /** The pipeline takes a chat message. */
  accepts: boolean;
  /** The harness of the agent that answers and continues the chat, when the pipeline has one. */
  replyHarness?: HarnessKind;
}

export interface PipelineEligibility {
  candidate: PipelineCandidate | null | undefined;
  /** The teammate that owns the pipeline, if any. */
  teammate: { enabled: boolean } | undefined;
  /** The project's teammates were read; without them a turned-off teammate cannot be told from none. */
  teamKnown: boolean;
  /** The harness catalog; empty while it has not been read. */
  harnesses: readonly { kind: HarnessKind; available: boolean }[];
}

/**
 * Whether a remembered pipeline may be selected without the person choosing it: the picker's own
 * rules (it takes a message, its teammate is turned on) plus an installed harness for its answering
 * agent. undefined while something is still being read.
 */
export function rememberedPipelineUsable(input: PipelineEligibility): boolean | undefined {
  const { candidate } = input;
  if (candidate === undefined) return undefined;
  if (candidate === null || !candidate.accepts) return false;
  if (!input.teamKnown || (input.teammate && !input.teammate.enabled)) return false;
  if (!candidate.replyHarness) return true;
  if (input.harnesses.length === 0) return undefined;
  return input.harnesses.some((item) => item.kind === candidate.replyHarness && item.available);
}

/**
 * The remembered choices with only one project's executor replaced, for a chat that starts long
 * after the picks were read (a template is saved first). `current` is what is stored now, `known`
 * what this composer holds: the stored state wins, and the latest choice is left as it is.
 */
export function withExecutorIn(current: NewChatChoices, known: NewChatChoices, workspaceId: string, executor: RememberedExecutor): NewChatChoices {
  const projects = { ...known.projects, ...current.projects };
  const last = current.last ?? known.last;
  const base = projects[workspaceId] ?? choiceFor({ projects, ...(last ? { last } : {}) }, workspaceId) ?? {};
  return { projects: { ...projects, [workspaceId]: { ...base, executor } }, ...(last ? { last } : {}) };
}
