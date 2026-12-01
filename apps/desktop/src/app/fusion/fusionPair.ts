import type { HarnessKind, PermissionMode, WorkspaceModel } from '../../../../../contracts/workspace-v15';
import {
  DEFAULT_FUSION_OPTIONS,
  type FusionOptionsV1,
  type FusionPairV1,
  type FusionRoleNameV1,
  type FusionRoleV1,
} from '../../host-api/fusionClient';

/**
 * Pure helpers of the Fusion pair picker (ADR-043). The host (`checkPair`)
 * decides whether a pair can start; this module only builds the pair and
 * words the host's answer. Every returned string is an English locale key.
 */

/** Harnesses that can lead a Fusion chat (they register the host tool `sidekick`). */
export const FUSION_LEADS = ['nano', 'claude-code', 'codex'] as const satisfies readonly HarnessKind[];
/** Harnesses that can be the persistent sidekick. */
export const FUSION_SIDEKICKS = ['claude-code', 'codex', 'pi', 'nano'] as const satisfies readonly HarnessKind[];

export const FUSION_PERMISSION_MODES = ['native', 'read-only', 'workspace-write', 'full-access'] as const satisfies readonly PermissionMode[];

export interface FusionPermissionChoice {
  value: PermissionMode;
  /** English locale keys (shared with the new-chat composer). */
  label: string;
  description: string;
}

export const FUSION_PERMISSION_CHOICES: readonly FusionPermissionChoice[] = [
  { value: 'native', label: 'Harness settings', description: 'Use the permissions configured in the harness' },
  { value: 'read-only', label: 'Read only', description: 'The agent can read but not change files' },
  { value: 'workspace-write', label: 'Edit project', description: 'Changes limited to the project folder' },
  { value: 'full-access', label: 'Full access', description: 'No native restrictions — use with care' },
];

export const isFusionLead = (harness: HarnessKind | string): harness is (typeof FUSION_LEADS)[number] =>
  (FUSION_LEADS as readonly string[]).includes(harness);

export const isFusionSidekick = (harness: HarnessKind | string): harness is (typeof FUSION_SIDEKICKS)[number] =>
  (FUSION_SIDEKICKS as readonly string[]).includes(harness);

/**
 * The least-authority modes the host admits for a pair, from the same matrix as the
 * host check (ADR-076). Same-harness Nano and Claude Code pairs use their native
 * approval policies. Pi sidekicks need full access, and Codex sidekicks can edit
 * the project with its sandbox. A Codex sidekick still needs the Codex sandbox on
 * this computer, which only the host can check.
 */
export function defaultPermissionModes(sidekick: HarnessKind, lead: HarnessKind = sidekick): { lead: PermissionMode; sidekick: PermissionMode } {
  if (lead === 'nano' && sidekick === 'nano') return { lead: 'native', sidekick: 'native' };
  if (sidekick === 'pi' || sidekick === 'nano') return { lead: 'full-access', sidekick: 'full-access' };
  if (lead === sidekick) return sidekick === 'claude-code' ? { lead: 'native', sidekick: 'native' } : { lead: 'workspace-write', sidekick: 'workspace-write' };
  return { lead: 'full-access', sidekick: sidekick === 'claude-code' ? 'full-access' : 'workspace-write' };
}

/**
 * The pair a fresh picker starts with: a lead and, when possible, a sidekick
 * of the other vendor (cross-vendor pairs are the point of Fusion). Returns
 * undefined while no harness can lead.
 */
export function defaultPair(available: readonly HarnessKind[]): FusionPairV1 | undefined {
  const lead = FUSION_LEADS.find((kind) => available.includes(kind));
  if (lead === undefined) return undefined;
  const sidekick =
    FUSION_SIDEKICKS.find((kind) => kind !== lead && available.includes(kind)) ??
    FUSION_SIDEKICKS.find((kind) => available.includes(kind)) ??
    lead;
  const modes = defaultPermissionModes(sidekick, lead);
  return {
    lead: { harness: lead, permissionMode: modes.lead },
    sidekick: { harness: sidekick, permissionMode: modes.sidekick },
    options: { ...DEFAULT_FUSION_OPTIONS },
  };
}

/** A role on another harness: its model and reasoning belong to the old harness and are dropped. */
export function withHarness(role: FusionRoleV1, harness: HarnessKind): FusionRoleV1 {
  if (role.harness === harness) return role;
  return { harness, permissionMode: role.permissionMode };
}

/** A role with another model; tuning stays only when the new model offers it. */
export function withModel(role: FusionRoleV1, model: WorkspaceModel | undefined, supportsFast: boolean): FusionRoleV1 {
  const level = role.thinkingLevel !== undefined && model?.thinkingLevels?.includes(role.thinkingLevel) ? role.thinkingLevel : undefined;
  return {
    harness: role.harness,
    permissionMode: role.permissionMode,
    ...(model ? { model } : {}),
    ...(level !== undefined ? { thinkingLevel: level } : {}),
    ...(supportsFast && role.serviceTier === 'fast' ? { serviceTier: 'fast' } : {}),
  };
}

export function withThinkingLevel(role: FusionRoleV1, level: string): FusionRoleV1 {
  const next: FusionRoleV1 = {
    harness: role.harness,
    permissionMode: role.permissionMode,
    ...(role.model ? { model: role.model } : {}),
    ...(role.serviceTier === 'fast' ? { serviceTier: 'fast' } : {}),
  };
  return level ? { ...next, thinkingLevel: level } : next;
}

export function withServiceTier(role: FusionRoleV1, fast: boolean): FusionRoleV1 {
  const next: FusionRoleV1 = {
    harness: role.harness,
    permissionMode: role.permissionMode,
    ...(role.model ? { model: role.model } : {}),
    ...(role.thinkingLevel ? { thinkingLevel: role.thinkingLevel } : {}),
  };
  return fast ? { ...next, serviceTier: 'fast' } : next;
}

export function withPermission(role: FusionRoleV1, permissionMode: PermissionMode): FusionRoleV1 {
  return role.permissionMode === permissionMode ? role : { ...role, permissionMode };
}

export function withOptions(pair: FusionPairV1, options: Partial<FusionOptionsV1>): FusionPairV1 {
  return { ...pair, options: { ...pair.options, ...options } };
}

/** The pair with one more selection; an old harness's model never travels to a new harness. */
export function withRole(pair: FusionPairV1, role: FusionRoleNameV1, value: FusionRoleV1): FusionPairV1 {
  if (role === 'sidekick') return { ...pair, sidekick: value };
  const options = value.harness === 'nano' && pair.options.leadNativeSubagents ? { ...pair.options, leadNativeSubagents: false } : pair.options;
  return { ...pair, lead: value, options };
}

/** A stable key of the pair, to drop repeated checks and answers of an older pair. */
export function pairKey(pair: FusionPairV1): string {
  const role = (value: FusionRoleV1): unknown[] => [
    value.harness,
    value.permissionMode,
    value.model?.provider ?? null,
    value.model?.id ?? null,
    value.thinkingLevel ?? null,
    value.serviceTier ?? null,
  ];
  const { briefPolicy, pushback, autoDeliver, leadNativeSubagents } = pair.options;
  return JSON.stringify([role(pair.lead), role(pair.sidekick), briefPolicy, pushback, autoDeliver, leadNativeSubagents]);
}

/** The pair a project remembers between starts, with each role's model, reasoning and speed. */
export const FUSION_PAIR_MEMORY_KEY = 'piui.fusion.pair.v1';

export function rememberFusionPair(pair: FusionPairV1, storage: Pick<Storage, 'setItem'> | undefined = undefined): void {
  try {
    (storage ?? localStorage).setItem(FUSION_PAIR_MEMORY_KEY, rememberablePair(pair));
  } catch {
    // Remembering is a convenience only.
  }
}

export function sidekickModelRequiresRestart(next: FusionRoleV1, current: WorkspaceModel | undefined): boolean {
  return (next.harness === 'codex' || next.harness === 'nano') && next.model?.provider !== current?.provider;
}

export function rememberablePair(pair: FusionPairV1): string {
  const role = (value: FusionRoleV1): FusionRoleV1 => ({
    harness: value.harness,
    permissionMode: value.permissionMode,
    ...(value.model ? { model: value.model } : {}),
    ...(value.thinkingLevel ? { thinkingLevel: value.thinkingLevel } : {}),
    ...(value.serviceTier === 'fast' ? { serviceTier: 'fast' as const } : {}),
  });
  return JSON.stringify({ lead: role(pair.lead), sidekick: role(pair.sidekick), options: pair.options });
}

/** A remembered role checked against the harness's fresh model catalog. */
export interface CatalogCheck {
  role: FusionRoleV1;
  /** The remembered model is no longer in the catalog: the role keeps it and the picker flags it. */
  missingModel: boolean;
  /** The remembered reasoning level is not offered by the model any more (it is dropped). */
  droppedThinking: boolean;
}

/**
 * Never silently replaces a remembered model: a model the catalog lacks stays selected and is
 * flagged, so the person decides. Reasoning the model no longer offers is dropped and said so.
 */
export function checkRoleAgainstCatalog(role: FusionRoleV1, catalog: readonly WorkspaceModel[]): CatalogCheck {
  const model = role.model;
  if (model === undefined) return { role, missingModel: false, droppedThinking: false };
  const fresh = catalog.find((entry) => entry.id === model.id && (entry.provider ?? null) === (model.provider ?? null));
  if (fresh === undefined) return { role, missingModel: true, droppedThinking: false };
  const keepThinking = role.thinkingLevel === undefined || (fresh.thinkingLevels?.includes(role.thinkingLevel) ?? false);
  const next: FusionRoleV1 = {
    harness: role.harness,
    permissionMode: role.permissionMode,
    model: fresh,
    ...(keepThinking && role.thinkingLevel !== undefined ? { thinkingLevel: role.thinkingLevel } : {}),
    ...(role.serviceTier === 'fast' ? { serviceTier: 'fast' as const } : {}),
  };
  return { role: next, missingModel: false, droppedThinking: !keepThinking };
}

const isMode = (value: unknown): value is PermissionMode => (FUSION_PERMISSION_MODES as readonly unknown[]).includes(value);

/** A remembered model reference: an id and a name (the fresh catalog fills the rest). */
function rememberedModel(value: unknown): WorkspaceModel | undefined {
  if (typeof value !== 'object' || value === null) return undefined;
  const { id, name } = value as Record<string, unknown>;
  if (typeof id !== 'string' || !id || typeof name !== 'string') return undefined;
  return value as WorkspaceModel;
}

/**
 * The remembered pair if it is still valid and its harnesses are available;
 * anything else returns undefined and the caller starts from the default.
 */
export function restorePair(raw: string | null, available: readonly HarnessKind[]): FusionPairV1 | undefined {
  if (!raw) return undefined;
  let value: unknown;
  try {
    value = JSON.parse(raw) as unknown;
  } catch {
    return undefined;
  }
  if (typeof value !== 'object' || value === null) return undefined;
  const { lead, sidekick, options } = value as Record<string, unknown>;
  const role = (candidate: unknown, allowed: (harness: string) => boolean): FusionRoleV1 | undefined => {
    if (typeof candidate !== 'object' || candidate === null) return undefined;
    const { harness, permissionMode, model, thinkingLevel, serviceTier } = candidate as Record<string, unknown>;
    if (typeof harness !== 'string' || !allowed(harness) || !available.includes(harness as HarnessKind) || !isMode(permissionMode)) return undefined;
    const remembered = rememberedModel(model);
    return {
      harness: harness as HarnessKind,
      permissionMode,
      ...(remembered ? { model: remembered } : {}),
      ...(typeof thinkingLevel === 'string' && thinkingLevel ? { thinkingLevel } : {}),
      ...(serviceTier === 'fast' ? { serviceTier: 'fast' as const } : {}),
    };
  };
  const leadRole = role(lead, isFusionLead);
  const sidekickRole = role(sidekick, isFusionSidekick);
  if (!leadRole || !sidekickRole || typeof options !== 'object' || options === null) return undefined;
  const { briefPolicy, pushback, autoDeliver, leadNativeSubagents } = options as Record<string, unknown>;
  return {
    lead: leadRole,
    sidekick: sidekickRole,
    options: {
      briefPolicy: briefPolicy === 'outline' ? 'outline' : 'prescriptive',
      pushback: pushback === true,
      autoDeliver: autoDeliver !== false,
      leadNativeSubagents: leadRole.harness !== 'nano' && leadNativeSubagents === true,
    },
  };
}
