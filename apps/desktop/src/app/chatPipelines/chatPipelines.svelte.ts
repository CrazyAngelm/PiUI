/**
 * Chat pipelines (ADR-040): a chat whose messages start a saved pipeline of
 * its project. The chat itself is an ordinary workspace session (the harness
 * of the pipeline's answering step), so follow-ups talk to that agent
 * directly. Runs are started through orchestration v6 with a `chat` trigger
 * and the `message` input; the pipeline library remembers which runs belong
 * to which chat. Native histories are never rewritten: a finished run's
 * result reaches the chat's agent only inside the person's next message.
 */
import { SvelteSet } from 'svelte/reactivity';
import { hostSupports, remoteMode } from '../nano/remoteMode';
import { teammates } from '../team/teammatesStore.svelte';
import { choicePrompt, readPipelineChoice } from './automaticSelection';
import type { HarnessKind, PermissionMode, SessionSnapshot, WorkspaceModel } from '../../../../../contracts/workspace-v15';
import {
  orchestrationError,
  orchestrationHost,
  type DefinitionSummary,
  type OrchestrationClient,
  type OrchestrationRunV6,
  type PipelineInput,
  type PipelineStep,
  type RunInputValue,
  type TaskRecord,
} from '../../host-api/orchestrationClient';
import { pipelineLibraryHost, type ChatPipelineV1, type PipelineLibraryCommandV1, type PipelineLibraryResultV1, type PipelineTemplateV1 } from '../../host-api/pipelineLibraryClient';
import { resolveRunInputs } from '../../host-api/runInputs';
import { coalesceReads } from '../../lib/coalescedReads';
import { readWorkspaceHistory } from '../../host-api/workspaceHistory';
import type { AgentGraph } from '../../features/orchestration/agentGraph';
import { performRunAction } from '../../features/orchestration/runActions';
import { harnessConfiguration } from '../../harness-adapters';
import { formatValue } from '../runs/runPresentation';
import { acceptsChat, answerTask, chatInput, extraInputs, outputsAnswer, replyStep, runMessage, runReply, withPipelineContext, type PipelineContext } from './chatPipeline';

export interface PipelineLibraryClient {
  request(command: PipelineLibraryCommandV1): Promise<PipelineLibraryResultV1>;
}

/** Everything a chat needs to send through one saved pipeline. */
export interface ChatPipelineDetail {
  readonly commandId: string;
  readonly name: string;
  readonly teamId: string;
  readonly pipelineId: string;
  readonly inputs: readonly PipelineInput[];
  readonly accepts: boolean;
  /** The agent that answers and then continues the chat. */
  readonly reply?: { readonly stepName: string; readonly harness: HarnessKind; readonly model?: WorkspaceModel };
}

export interface ProjectLibrary {
  readonly templates: readonly PipelineTemplateV1[];
  readonly chatDefault?: string;
}

/** What starting a chat needs from the workspace store (kept narrow for tests). */
export interface ChatCreator {
  createChat(
    request: { workspaceId: string; harness: HarnessKind; model?: WorkspaceModel; permissionMode: PermissionMode; text: string },
    options: { open: boolean; title?: string },
  ): Promise<{ sessionId: string; error?: string }>;
}

export class ChatPipelineError extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'ChatPipelineError';
  }
}

interface AutomaticPreparation {
  readonly id: string;
  readonly workspaceId: string;
}

interface AutomaticSelection extends AutomaticPreparation {
  readonly message: string;
  readonly prompt: string;
  readonly choices: readonly ChatPipelineDetail[];
  sawTurn: boolean;
  launching: boolean;
}

const TERMINAL = new Set<OrchestrationRunV6['status']>(['succeeded', 'failed', 'cancelled']);

export function runFinished(run: OrchestrationRunV6 | undefined): boolean {
  return run !== undefined && TERMINAL.has(run.status);
}

export class ChatPipelinesStore {
  /** Launch commands per project. */
  commands = $state<Record<string, readonly DefinitionSummary[]>>({});
  commandErrors = $state<Record<string, string>>({});
  /** Keyed `${workspaceId}:${commandId}`. */
  details = $state<Record<string, ChatPipelineDetail>>({});
  libraries = $state<Record<string, ProjectLibrary>>({});
  /** Pipeline binding per chat; null once known to have none. */
  chats = $state<Record<string, ChatPipelineV1 | null>>({});
  runs = $state<Record<string, OrchestrationRunV6>>({});
  /** Answer text per finished run. */
  answers = $state<Record<string, string>>({});
  readonly loadingProjects = new SvelteSet<string>();

  private readonly automatic = new Map<string, AutomaticPreparation | AutomaticSelection>();
  automaticStatus = $state<Record<string, { pending: boolean; error?: string }>>({});

  private stopLive: (() => void) | undefined;
  private liveStarting = false;
  private readonly pendingDetails = new Map<string, Promise<ChatPipelineDetail>>();
  private readonly pendingAnswers = new Map<string, Promise<string>>();
  private readonly projectReads = coalesceReads((workspaceId: string) => this.readProject(workspaceId), (workspaceId) => workspaceId);
  /** One `get_run` in flight per run; invalidations that arrive meanwhile share one more read. */
  private readonly runReads = coalesceReads(
    (target: { workspaceId: string; runId: string }) => this.fetchRun(target.workspaceId, target.runId),
    (target) => `${target.workspaceId}:${target.runId}`,
  );

  constructor(
    private readonly client: OrchestrationClient = orchestrationHost,
    private readonly library: PipelineLibraryClient = pipelineLibraryHost,
    private readonly readHistory: typeof readWorkspaceHistory = readWorkspaceHistory,
  ) {}

  private detailKey(workspaceId: string, commandId: string): string {
    return `${workspaceId}:${commandId}`;
  }

  detailFor(workspaceId: string, commandId: string | undefined): ChatPipelineDetail | undefined {
    return commandId ? this.details[this.detailKey(workspaceId, commandId)] : undefined;
  }

  /** Saved pipelines of a project with their chat readiness, plus its library. */
  async loadProject(workspaceId: string): Promise<void> {
    if (!hostSupports('orchestration_catalog_v6') || !workspaceId) return;
    await this.projectReads.request(workspaceId);
  }

  private async readProject(workspaceId: string): Promise<void> {
    this.loadingProjects.add(workspaceId);
    try {
      const [catalog] = await Promise.all([
        this.client.orchestration_catalog_v6({ workspaceId }).catch((cause: unknown) => {
          this.commandErrors = { ...this.commandErrors, [workspaceId]: orchestrationError(cause).message };
          return undefined;
        }),
        this.loadLibrary(workspaceId),
      ]);
      if (!catalog) return;
      const { [workspaceId]: _cleared, ...errors } = this.commandErrors;
      this.commandErrors = errors;
      this.commands = { ...this.commands, [workspaceId]: catalog.launchCommands };
      // Remote team details use catalog names only. Starting a chat pipeline is local.
      if (remoteMode) return;
      await Promise.all(catalog.launchCommands.map((command) => this.detail(workspaceId, command.id, true).catch(() => undefined)));
    } finally {
      this.loadingProjects.delete(workspaceId);
    }
  }

  /**
   * The project's launch commands by name, read again on every call (the editor saves without telling
   * this store). Unlike `loadProject` it reads no definitions and no library: a screen that only lists a
   * few pipelines asks for the details of those itself.
   */
  async loadCommands(workspaceId: string): Promise<readonly DefinitionSummary[] | undefined> {
    if (remoteMode || !hostSupports('orchestration_catalog_v6') || !workspaceId) return undefined;
    return this.refreshCommands(workspaceId);
  }

  async loadLibrary(workspaceId: string): Promise<ProjectLibrary | undefined> {
    if (remoteMode) return undefined;
    try {
      const result = await this.library.request({ type: 'list', workspaceId });
      if (result.type !== 'library') return undefined;
      const library: ProjectLibrary = { templates: result.templates, ...(result.chatDefault ? { chatDefault: result.chatDefault } : {}) };
      this.libraries = { ...this.libraries, [workspaceId]: library };
      return library;
    } catch {
      // The library is optional: pipelines still load and chats stay direct.
      return undefined;
    }
  }

  /** Loads (or reloads with `fresh`) the definitions behind one launch command. */
  detail(workspaceId: string, commandId: string, fresh = false): Promise<ChatPipelineDetail> {
    const key = this.detailKey(workspaceId, commandId);
    const known = this.details[key];
    if (known && !fresh) return Promise.resolve(known);
    const pending = this.pendingDetails.get(key);
    if (pending) return pending;
    const load = this.fetchDetail(workspaceId, commandId).finally(() => this.pendingDetails.delete(key));
    this.pendingDetails.set(key, load);
    return load;
  }

  private async fetchDetail(workspaceId: string, commandId: string): Promise<ChatPipelineDetail> {
    let detail: ChatPipelineDetail;
    try {
      const command = await this.client.orchestration_get_launch_command_v6({ workspaceId, id: commandId });
      if (!command) throw new ChatPipelineError('This pipeline is no longer saved. Choose another one.');
      const [pipeline, team] = await Promise.all([
        this.client.orchestration_get_pipeline_v6({ workspaceId, id: command.value.pipelineId }),
        this.client.orchestration_get_team_v6({ workspaceId, id: command.value.teamId }),
      ]);
      if (!pipeline || !team) throw new ChatPipelineError('This pipeline is no longer saved. Choose another one.');
      const step = replyStep(pipeline.value.steps);
      const member = step ? team.value.members.find((item) => item.id === step.assignedMemberId) : undefined;
      const profile = member ? await this.client.orchestration_get_profile_v6({ workspaceId, id: member.profileId }) : null;
      const inputs = pipeline.value.inputs ?? [];
      const model = profile?.value.model.trim();
      detail = {
        commandId,
        name: command.value.name || pipeline.value.name,
        teamId: command.value.teamId,
        pipelineId: command.value.pipelineId,
        inputs,
        accepts: acceptsChat(inputs),
        ...(step && profile
          ? {
              reply: {
                stepName: step.name || step.id,
                harness: profile.value.harness as HarnessKind,
                ...(model ? { model: { id: model, name: model, ...(profile.value.modelProvider ? { provider: profile.value.modelProvider } : {}) } } : {}),
              },
            }
          : {}),
      };
    } catch (cause) {
      throw cause instanceof ChatPipelineError ? cause : new ChatPipelineError(orchestrationError(cause).message);
    }
    this.details = { ...this.details, [this.detailKey(workspaceId, commandId)]: detail };
    return detail;
  }

  /** Re-reads the project's launch commands (not their details); undefined when the host could not answer. */
  private async refreshCommands(workspaceId: string): Promise<readonly DefinitionSummary[] | undefined> {
    try {
      const catalog = await this.client.orchestration_catalog_v6({ workspaceId });
      this.commands = { ...this.commands, [workspaceId]: catalog.launchCommands };
      return catalog.launchCommands;
    } catch {
      return undefined;
    }
  }

  /**
   * Saves a template draft (ADR-053) as a new pipeline of the project and
   * returns its launch command id. Every id is fresh and no revision is sent,
   * so the host can create but never overwrite; a failed save leaves nothing.
   * After a failure the project is read again: a command with the draft's id
   * means the host did commit before the answer was lost.
   */
  async saveTemplate(workspaceId: string, graph: AgentGraph): Promise<string> {
    const { saveGraph } = await import('../pipelines/graphDocument');
    try {
      await saveGraph(this.client, workspaceId, graph, new Map());
    } catch (cause) {
      const known = await this.refreshCommands(workspaceId);
      if (known?.some((command) => command.id === graph.id)) return graph.id;
      throw cause instanceof ChatPipelineError ? cause : new ChatPipelineError(orchestrationError(cause).message);
    }
    await this.refreshCommands(workspaceId);
    return graph.id;
  }

  async setChatDefault(workspaceId: string, commandId: string | undefined): Promise<void> {
    const result = await this.library.request({ type: 'setChatDefault', workspaceId, ...(commandId ? { launchCommandId: commandId } : {}) });
    if (result.type === 'library') {
      this.libraries = { ...this.libraries, [workspaceId]: { templates: result.templates, ...(result.chatDefault ? { chatDefault: result.chatDefault } : {}) } };
    }
  }

  // ---- chats ----------------------------------------------------------

  async loadChat(sessionId: string): Promise<ChatPipelineV1 | null> {
    // Nothing is written here: this runs inside the chat view's effect, which would track the write.
    if (remoteMode) return null;
    try {
      const result = await this.library.request({ type: 'chat', sessionId });
      const chat = result.type === 'chat' ? result.chat : null;
      this.putChat(sessionId, chat);
      if (chat) void this.loadRuns(chat);
      return chat;
    } catch {
      this.putChat(sessionId, null);
      return null;
    }
  }

  private putChat(sessionId: string, chat: ChatPipelineV1 | null): void {
    this.chats = { ...this.chats, [sessionId]: chat };
  }

  async setChatPipeline(sessionId: string, workspaceId: string, commandId: string | undefined): Promise<void> {
    const result = await this.library.request({ type: 'setChatPipeline', sessionId, workspaceId, ...(commandId ? { launchCommandId: commandId } : {}) });
    if (result.type === 'chat') this.putChat(sessionId, result.chat);
  }

  private async loadRuns(chat: ChatPipelineV1): Promise<void> {
    this.ensureLive();
    await Promise.all(chat.runs.filter((entry) => !runFinished(this.runs[entry.runId])).map((entry) => this.refreshRun(chat.workspaceId, entry.runId)));
  }

  /** Resolves after a read of the run that started after this call. */
  refreshRun(workspaceId: string, runId: string): Promise<void> {
    return this.runReads.request({ workspaceId, runId });
  }

  private async fetchRun(workspaceId: string, runId: string): Promise<void> {
    try {
      const run = await this.client.orchestration_get_run_v6({ workspaceId, runId });
      if (run) this.putRun(run);
    } catch {
      // The card keeps its last known state and offers to open the run.
    }
  }

  private putRun(run: OrchestrationRunV6): void {
    const known = this.runs[run.id];
    if (known && known.revision > run.revision) return;
    this.runs = { ...this.runs, [run.id]: run };
    if (run.status === 'succeeded' && this.answers[run.id] === undefined) void this.answer(run);
  }

  private ensureLive(): void {
    if (this.stopLive || this.liveStarting) return;
    this.liveStarting = true;
    void this.client
      .listen((event) => {
        if (this.runs[event.runId] && event.revision > (this.runs[event.runId]?.revision ?? -1)) void this.refreshRun(event.workspaceId, event.runId);
      })
      .then(
        (stop) => {
          this.stopLive = stop;
        },
        () => undefined,
      )
      .finally(() => {
        this.liveStarting = false;
      });
  }

  /** The answering step's final text: a script's output or the agent's last answer. */
  answer(run: OrchestrationRunV6): Promise<string> {
    const known = this.answers[run.id];
    if (known !== undefined) return Promise.resolve(known);
    const pending = this.pendingAnswers.get(run.id);
    if (pending) return pending;
    const load = this.fetchAnswer(run)
      .then((text) => {
        this.answers = { ...this.answers, [run.id]: text };
        return text;
      })
      .finally(() => this.pendingAnswers.delete(run.id));
    this.pendingAnswers.set(run.id, load);
    return load;
  }

  private async fetchAnswer(run: OrchestrationRunV6): Promise<string> {
    // v6.7: a pipeline that declares outputs answers with them.
    const declared = await outputsAnswer(run, (step, task) => this.stepText(step, task), formatValue);
    if (declared !== undefined) return declared;
    const found = answerTask(run);
    if (!found) return '';
    return (await this.stepText(found.step, found.task)) ?? '';
  }

  /** A step's whole result text: its recorded output, else the agent's final native answer. */
  async stepText(step: PipelineStep, task: TaskRecord, allowLastAnswer: boolean = true): Promise<string | undefined> {
    if (task.output?.text) return task.output.text;
    const sessionId = task.resultReference?.sessionId ?? task.execution?.id;
    if (sessionId && step.executor?.type !== 'script' && step.executor?.type !== 'plugin' && step.executor?.type !== 'pipeline') {
      try {
        const blocks = await this.readHistory(sessionId);
        const answers = blocks.filter((block) => block.kind === 'assistant' && block.text);
        const exact = task.resultReference?.blockId ? answers.find((block) => block.id === task.resultReference?.blockId) : undefined;
        const text = (exact ?? (allowLastAnswer ? answers.at(-1) : undefined))?.text;
        if (text) return text;
      } catch {
        // Fall back to the recorded result fields.
      }
    }
    return task.resultData ? formatValue(task.resultData) : undefined;
  }

  // ---- sending --------------------------------------------------------

  /**
   * Creates the chat (the answering agent's harness) and starts the first
   * run for its message. Returns the new chat id.
   */
  async startChat(
    creator: ChatCreator,
    request: {
      workspaceId: string;
      commandId: string;
      text: string;
      values: Readonly<Record<string, RunInputValue>>;
      permissionMode: PermissionMode;
      /** Used when the pipeline has no agent step to continue with. */
      fallbackHarness: HarnessKind;
      available: readonly HarnessKind[];
      safeMode: boolean;
      title: string;
    },
  ): Promise<string> {
    const detail = await this.detail(request.workspaceId, request.commandId, true);
    const inputs = this.checkedInputs(detail, request.text, request.values);
    const harness = detail.reply && request.available.includes(detail.reply.harness) ? detail.reply.harness : request.fallbackHarness;
    const model = detail.reply?.harness === harness ? detail.reply.model : undefined;
    const { sessionId } = await creator.createChat(
      { workspaceId: request.workspaceId, harness, permissionMode: request.permissionMode, text: '', ...(model ? { model } : {}) },
      { open: true, title: request.title },
    );
    // Only the first message goes through the pipeline; follow-ups talk to the chat's agent.
    await this.startRun(detail, request.workspaceId, sessionId, inputs, request.safeMode);
    return sessionId;
  }

  /** An explicit per-message choice authorizes one launch from this project's saved catalog. */
  async prepareAutomatic(workspaceId: string, sessionId: string, message: string, context: string): Promise<AutomaticSelection> {
    if (this.automatic.has(sessionId)) throw new ChatPipelineError('Wait for the agent to choose a pipeline.');
    const preparation = { id: crypto.randomUUID(), workspaceId };
    this.automatic.set(sessionId, preparation);
    this.automaticStatus = { ...this.automaticStatus, [sessionId]: { pending: true } };
    try {
      const [commands] = await Promise.all([this.loadCommands(workspaceId), teammates.ensure(workspaceId, true)]);
      if (!commands || teammates.errors[workspaceId]) throw new ChatPipelineError('Pipelines could not be loaded. Try again.');
      const saved = commands.filter(command => !teammates.byLaunchCommand(workspaceId, command.id));
      const details = await Promise.allSettled(saved.map(command => this.detail(workspaceId, command.id, true)));
      const choices = details.flatMap(result => {
        if (result.status !== 'fulfilled' || !result.value.accepts) return [];
        const detail = result.value;
        const input = chatInput(detail.inputs);
        return input && resolveRunInputs(detail.inputs, { [input.name]: message }).ok ? [detail] : [];
      });
      if (this.automatic.get(sessionId) !== preparation) throw new ChatPipelineError('Pipeline selection was cancelled.');
      if (!choices.length) throw new ChatPipelineError('No saved pipeline can run with this message alone.');
      const prompt = choicePrompt(preparation.id, choices.map(({ commandId, name }) => ({ commandId, name })), context);
      const selection: AutomaticSelection = { ...preparation, message, prompt, choices, sawTurn: false, launching: false };
      this.automatic.set(sessionId, selection);
      return selection;
    } catch (cause) {
      this.cancelAutomatic(sessionId, preparation.id);
      throw cause;
    }
  }

  cancelAutomatic(sessionId: string, selectionId?: string): void {
    if (selectionId && this.automatic.get(sessionId)?.id !== selectionId) return;
    this.automatic.delete(sessionId);
    if (!this.automaticStatus[sessionId]) return;
    const { [sessionId]: _removed, ...rest } = this.automaticStatus;
    this.automaticStatus = rest;
  }

  recheckAutomatic(allowed: (workspaceId: string, sessionId: string) => boolean): void {
    for (const [sessionId, selection] of this.automatic) {
      if (!allowed(selection.workspaceId, sessionId)) this.cancelAutomatic(sessionId, selection.id);
    }
  }

  observeAutomaticStatus(sessionId: string, status: SessionSnapshot['session']['status']): void {
    if (status === 'idle') return;
    const selection = this.automatic.get(sessionId);
    if (!selection) return;
    if (status === 'closed' || status === 'failed' || status === 'stopping'
      || !('prompt' in selection) || selection.launching) {
      this.cancelAutomatic(sessionId, selection.id);
    } else {
      selection.sawTurn = true;
    }
  }

  observeAutomatic(snapshot: SessionSnapshot, current: () => SessionSnapshot | undefined): void {
    const sessionId = snapshot.session.id;
    const selection = this.automatic.get(sessionId);
    if (!selection) return;
    if (!current()) {
      this.cancelAutomatic(sessionId, selection.id);
      return;
    }
    if (snapshot.session.status !== 'idle') {
      this.observeAutomaticStatus(sessionId, snapshot.session.status);
      return;
    }
    if (!('prompt' in selection) || selection.launching) return;
    const decision = readPipelineChoice(snapshot.blocks, selection.id);
    if (decision.kind === 'waiting' && !selection.sawTurn) return;
    const choice = decision.kind === 'picked' && selection.choices.find(item => item.commandId === decision.commandId);
    if (!choice || snapshot.session.workspaceId !== selection.workspaceId) {
      this.failAutomatic(sessionId, selection.id, 'The agent did not select a saved pipeline.');
      return;
    }
    // Keep the authorization cancellable while the saved pipeline is reloaded.
    selection.launching = true;
    void this.launchAutomatic(sessionId, selection, choice, current);
  }

  private failAutomatic(sessionId: string, selectionId: string, error: string): void {
    if (this.automatic.get(sessionId)?.id !== selectionId) return;
    this.automatic.delete(sessionId);
    this.automaticStatus = { ...this.automaticStatus, [sessionId]: { pending: false, error } };
  }

  private async launchAutomatic(sessionId: string, selection: AutomaticSelection, choice: ChatPipelineDetail, current: () => SessionSnapshot | undefined): Promise<void> {
    try {
      const [fresh] = await Promise.all([
        this.detail(selection.workspaceId, choice.commandId, true),
        teammates.ensure(selection.workspaceId, true),
      ]);
      if (teammates.errors[selection.workspaceId]) throw new ChatPipelineError('Pipelines could not be loaded. Try again.');
      if (fresh.teamId !== choice.teamId || fresh.pipelineId !== choice.pipelineId || teammates.byLaunchCommand(selection.workspaceId, fresh.commandId)) {
        throw new ChatPipelineError('The selected pipeline changed. Ask the agent to choose again.');
      }
      const snapshot = current();
      const decision = snapshot && readPipelineChoice(snapshot.blocks, selection.id);
      if (this.automatic.get(sessionId) !== selection) return;
      if (snapshot?.session.status !== 'idle' || snapshot.session.workspaceId !== selection.workspaceId
        || decision?.kind !== 'picked' || decision.commandId !== choice.commandId) {
        this.cancelAutomatic(sessionId, selection.id);
        return;
      }
      await this.startRun(fresh, selection.workspaceId, sessionId, this.checkedInputs(fresh, selection.message, {}), false);
      this.cancelAutomatic(sessionId, selection.id);
    } catch (cause) {
      this.failAutomatic(sessionId, selection.id, cause instanceof Error ? cause.message : 'Could not start the selected pipeline.');
    }
  }

  /** Starts a run of the chat's pipeline for one message. */
  async send(request: {
    workspaceId: string;
    sessionId: string;
    commandId: string;
    text: string;
    values: Readonly<Record<string, RunInputValue>>;
    safeMode: boolean;
  }): Promise<OrchestrationRunV6> {
    const detail = await this.detail(request.workspaceId, request.commandId, true);
    return this.startRun(detail, request.workspaceId, request.sessionId, this.checkedInputs(detail, request.text, request.values), request.safeMode);
  }

  /** Starts the same pipeline again with a finished run's inputs. */
  async repeat(workspaceId: string, sessionId: string, run: OrchestrationRunV6, safeMode: boolean): Promise<OrchestrationRunV6> {
    const commandId = run.definition.launchCommand?.id;
    if (!commandId) throw new ChatPipelineError('This run was not started from a saved pipeline.');
    const detail = await this.detail(workspaceId, commandId, true);
    const values = Object.fromEntries(Object.entries(run.inputs ?? {}).filter(([name]) => detail.inputs.some((input) => input.name === name)));
    return this.startRun(detail, workspaceId, sessionId, this.checkedInputs(detail, runMessage(run), values), safeMode);
  }

  private checkedInputs(detail: ChatPipelineDetail, text: string, values: Readonly<Record<string, RunInputValue>>): Record<string, RunInputValue> {
    const chat = chatInput(detail.inputs);
    if (!chat) throw new ChatPipelineError('This pipeline does not accept chat messages. Add a message input to its start.');
    const known = new Set(extraInputs(detail.inputs).map((input) => input.name));
    const inputs: Record<string, RunInputValue> = { [chat.name]: text };
    for (const [name, value] of Object.entries(values)) if (known.has(name)) inputs[name] = value;
    const resolved = resolveRunInputs(detail.inputs, inputs);
    if (!resolved.ok) {
      const error = resolved.error;
      throw new ChatPipelineError(
        error.kind === 'too-long' || error.kind === 'total-too-long'
          ? 'The message is too long for a pipeline run.'
          : error.kind === 'missing-required'
            ? 'Fill in the pipeline inputs before sending.'
            : 'Check the pipeline inputs before sending.',
      );
    }
    return inputs;
  }

  private async startRun(
    detail: ChatPipelineDetail,
    workspaceId: string,
    sessionId: string,
    inputs: Record<string, RunInputValue>,
    safeMode: boolean,
  ): Promise<OrchestrationRunV6> {
    const outcome = await performRunAction(
      this.client,
      {
        type: 'start',
        request: {
          workspaceId,
          runId: crypto.randomUUID(),
          teamId: detail.teamId,
          pipelineId: detail.pipelineId,
          launchCommandId: detail.commandId,
          inputs,
          trigger: { kind: 'chat', sessionId },
        },
      },
      safeMode,
    );
    if (outcome.type === 'unconfirmed') throw new ChatPipelineError(outcome.error.message);
    this.ensureLive();
    this.putRun(outcome.run);
    await this.recordRun(sessionId, workspaceId, outcome.run.id, 'The run started, but this chat could not remember it. Find it in Runs.');
    return outcome.run;
  }

  /** Files a run under a chat; `failure` is what the person reads when the host could not remember it. */
  private async recordRun(sessionId: string, workspaceId: string, runId: string, failure: string): Promise<void> {
    try {
      const result = await this.library.request({ type: 'recordChatRun', sessionId, workspaceId, runId });
      if (result.type === 'chat') this.putChat(sessionId, result.chat);
    } catch {
      throw new ChatPipelineError(failure);
    }
  }

  /**
   * Continues a run in a chat (ADR-078): an ordinary chat with the agent that answered it, holding the
   * run as a card. The run's result reaches that agent inside the person's first message, as it does
   * for a run started from a chat. Nothing starts and no history is copied; a failed or stopped run
   * is handed on as a card only, and its model is not carried over because it may be why it failed.
   * The chat is opened only once the run is filed under it, so a first message can never go out
   * without the result; when filing fails the chat is opened anyway, to paste the result by hand.
   */
  async continueRun(
    creator: ChatCreator,
    request: {
      workspaceId: string;
      run: OrchestrationRunV6;
      /** What the person picked for new chats here; an agent that cannot honour it gets its own default. */
      permissionMode: PermissionMode;
      /** Used when the run has no agent step to continue with. */
      fallbackHarness: HarnessKind;
      available: readonly HarnessKind[];
      title: string;
      /** Called once the run is filed under the chat (not when filing failed). */
      onFiled?: (sessionId: string) => void;
      /** Shows the chat; the caller decides whether the person is still looking at this run. */
      open: (sessionId: string) => Promise<void>;
    },
  ): Promise<string> {
    if (!runFinished(request.run)) throw new ChatPipelineError('Wait for the run to finish before continuing it in a chat.');
    const reply = runReply(request.run);
    const harness = reply && request.available.includes(reply.harness) ? reply.harness : request.fallbackHarness;
    const model = request.run.status === 'succeeded' && reply?.harness === harness ? reply.model : undefined;
    const permissionMode = harnessConfiguration(harness).permissionModes.includes(request.permissionMode) ? request.permissionMode : 'native';
    const { sessionId } = await creator.createChat(
      { workspaceId: request.workspaceId, harness, permissionMode, text: '', ...(model ? { model } : {}) },
      { open: false, title: request.title },
    );
    this.ensureLive();
    this.putRun(request.run);
    try {
      await this.recordRun(sessionId, request.workspaceId, request.run.id, 'The chat was created, but it could not remember this run. Paste the result into it yourself.');
    } catch (error) {
      await request.open(sessionId);
      throw error;
    }
    request.onFiled?.(sessionId);
    await request.open(sessionId);
    return sessionId;
  }

  /** Finished runs whose result the chat's agent has not been given yet. */
  pendingResults(sessionId: string): OrchestrationRunV6[] {
    const chat = this.chats[sessionId];
    if (!chat) return [];
    return chat.runs
      .filter((entry) => !entry.consumed)
      .map((entry) => this.runs[entry.runId])
      .filter((run): run is OrchestrationRunV6 => runFinished(run));
  }

  /** The person's message with the pending results in front, and the runs it hands on. */
  async withResults(sessionId: string, text: string): Promise<{ text: string; runIds: string[] }> {
    const pending = this.pendingResults(sessionId);
    const succeeded = pending.filter((run) => run.status === 'succeeded');
    const contexts: PipelineContext[] = await Promise.all(
      succeeded.map(async (run) => ({
        pipelineName: run.definition.launchCommand?.name ?? run.definition.pipeline.name,
        runId: run.id,
        request: runMessage(run),
        result: await this.answer(run).catch(() => ''),
      })),
    );
    return { text: contexts.length ? withPipelineContext(contexts, text) : text, runIds: pending.map((run) => run.id) };
  }

  async consume(sessionId: string, runIds: readonly string[]): Promise<void> {
    if (!runIds.length) return;
    try {
      const result = await this.library.request({ type: 'consumeChatRuns', sessionId, runIds: [...runIds] });
      if (result.type === 'chat') this.putChat(sessionId, result.chat);
    } catch {
      // A later message would hand the same result on again; nothing is lost.
    }
  }

  dispose(): void {
    this.stopLive?.();
    this.stopLive = undefined;
  }
}

export const chatPipelines = new ChatPipelinesStore();
