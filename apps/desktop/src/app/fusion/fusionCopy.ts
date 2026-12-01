import {
  fusionError,
  type FusionCapabilitiesV1,
  type FusionCapabilityDimensionV1,
  type FusionRefusalV1,
  type FusionRoleNameV1,
} from '../../host-api/fusionClient';

/**
 * Words of the Fusion pair picker (ADR-043, ADR-076), apart from the pair helpers
 * so the first paint does not carry them. Every returned string is an English locale key.
 */

export interface RefusalCopy {
  /** What is wrong, as an English locale key. */
  title: string;
  /** What the person can change, as an English locale key. */
  hint: string;
}

/** The English locale key of a role name ("Lead" / "Sidekick"). */
export function roleLabel(role: FusionRoleNameV1): string {
  switch (role) {
    case 'lead':
      return 'Lead';
    case 'sidekick':
      return 'Sidekick';
    default:
      return assertNever(role);
  }
}

/** Why a sidekick exceeds the lead, per capability dimension (ADR-076). */
export function exceedsCopy(dimension: FusionCapabilityDimensionV1): string {
  switch (dimension) {
    case 'writes':
      return 'Every mode of this sidekick could change files the lead cannot.';
    case 'shell':
      return 'Every mode of this sidekick runs commands the lead cannot.';
    case 'network':
      return 'Every mode of this sidekick uses the network, which the lead cannot.';
    case 'mcp':
      return 'Every mode of this sidekick keeps MCP servers the lead cannot use.';
    default:
      return assertNever(dimension);
  }
}

/**
 * What the sidekick will effectively be allowed, as locale keys to join with
 * ", " (ADR-076). `undefined` capabilities: a native pair, the person's own
 * settings for that harness.
 */
export function allowancePhrases(capabilities: FusionCapabilitiesV1 | undefined): string[] {
  if (capabilities === undefined) return ['your own settings for this harness'];
  const { writes, shell, network, mcp, reads } = capabilities;
  if (writes === 'anywhere' && shell === 'unrestricted' && network === 'full') return ['full access to this computer'];
  const phrases: string[] = [];
  phrases.push(
    writes === 'none' ? 'no edits' : writes === 'workspace' ? 'edits in the project' : writes === 'approved' ? 'edits you approve' : 'edits anywhere',
  );
  phrases.push(
    shell === 'none'
      ? 'no commands'
      : shell === 'read-only-sandbox'
        ? 'commands in a read-only sandbox'
        : shell === 'workspace-sandbox'
          ? 'commands in a project sandbox'
          : shell === 'approved'
            ? 'commands you approve'
            : 'any command',
  );
  phrases.push(reads === 'workspace' ? 'reads the project only' : 'reads outside the project');
  if (network !== 'none') phrases.push(network === 'approved' ? 'network you approve' : 'network');
  if (mcp === 'configured') phrases.push('its MCP servers');
  return phrases;
}

/** Words for each host refusal of a pair. The role says which column to look at. */
export function refusalCopy(refusal: FusionRefusalV1, dimension: FusionCapabilityDimensionV1 | undefined = undefined): RefusalCopy {
  switch (refusal) {
    case 'lead-harness-unsupported':
      return {
        title: 'This harness cannot lead a Fusion chat.',
        hint: 'Choose Nano, Claude Code or Codex as the lead.',
      };
    case 'sidekick-harness-unsupported':
      return {
        title: 'This harness cannot be the sidekick.',
        hint: 'Choose Claude Code, Codex or Pi as the sidekick.',
      };
    case 'explicit-modes-required':
      return {
        title: 'Both roles need a concrete permission mode.',
        hint: 'A pair cannot rely on "Harness settings": pick Read only, Edit project or Full access for the lead and the sidekick.',
      };
    case 'sidekick-exceeds-lead':
      return dimension === undefined
        ? { title: 'The sidekick would be allowed more than the lead.', hint: 'Lower the sidekick permissions or raise the lead permissions.' }
        : { title: exceedsCopy(dimension), hint: 'Raise the lead permissions or choose another sidekick.' };
    case 'sidekick-needs-full-access':
      return {
        title: 'This sidekick can only run with full access.',
        hint: 'Pi runs only with full access, and Nano has no edit-only mode. Use Full access or Read only, or choose another sidekick.',
      };
    case 'codex-sandbox-unverified':
      return {
        title: 'The Codex sandbox could not be verified on this computer.',
        hint: 'Choose another harness for this role, or use Full access if you accept that.',
      };
    case 'read-only-lead':
      return {
        title: 'A read-only lead cannot review or take over the sidekick work.',
        hint: 'Give the lead at least the Edit project permission.',
      };
    default:
      return assertNever(refusal);
  }
}

/** The English locale key for a failed Fusion command (host error text never reaches the UI). */
export function fusionErrorText(error: unknown): string {
  const code = fusionError(error).code;
  switch (code) {
    case 'SAFE_MODE':
      return 'Safe mode is on, so Fusion cannot change anything. Restart Nano Desktop without safe mode.';
    case 'INVALID_ARGUMENT':
      return 'The host did not accept this request.';
    case 'NOT_FOUND':
      return 'This Fusion chat or round no longer exists.';
    case 'CONFLICT':
      return 'The state changed meanwhile. Try again.';
    case 'NOT_SUPPORTED':
      return 'This action is not available here.';
    case 'IO_ERROR':
      return 'The host could not save the Fusion state.';
    case 'SIGN_IN_REQUIRED':
      return 'Sign in to the harness first, then try again.';
    case 'NANO_SIGN_IN_REQUIRED':
      return 'Sign in to your Nano account to use Nano.';
    case 'FUSION_ROUND_OPEN':
      return 'Finish or stop the open sidekick round first.';
    case 'FUSION_ROUND_UNCERTAIN':
      return 'Reconcile or abandon the uncertain sidekick round first.';
    case 'FUSION_REPORT_PENDING':
      return 'Deliver the pending sidekick report first.';
    case 'FUSION_REPORT_UNCERTAIN':
      return 'Check, redeliver or dismiss the uncertain sidekick report first.';
    case 'FUSION_SIDEKICK_ATTACHED':
      return 'Stop the pair or detach the current sidekick before replacing it.';
    case 'FUSION_SIDEKICK_BUSY':
      return 'Wait for the current sidekick operation to finish.';
    case 'FUSION_CONTEXT_LOSS':
      return 'This change needs a fresh sidekick conversation. Review and confirm again.';
    case 'FUSION_MODEL_MISSING':
      return 'This model is missing from the current catalog. Choose another model.';
    case 'FUSION_SIDEKICK_NOT_ADMITTED':
      return "This sidekick does not fit the lead's permissions.";
    case 'FUSION_SIDEKICK_START_FAILED':
      return 'The new sidekick could not start. Check the harness and try again.';
    case 'RUNTIME_FAILED':
      return 'The harness could not apply the sidekick settings.';
    case 'NOT_TRUSTED':
      return 'Trust this project before changing the sidekick.';
    case 'unknown':
      return 'The Fusion action could not be completed.';
    default:
      return assertNever(code);
  }
}

function assertNever(value: never): never {
  throw new Error(`Unhandled Fusion value: ${String(value)}`);
}
