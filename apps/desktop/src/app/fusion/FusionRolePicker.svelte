<script lang="ts" module>
  import type { HarnessKind } from '../../../../../contracts/workspace-v15';

  /** One harness as the catalog reports it. */
  export interface FusionHarnessOption {
    kind: HarnessKind;
    name: string;
    available: boolean;
    reason?: string | undefined;
  }
</script>

<script lang="ts">
  import Brain from '@lucide/svelte/icons/brain';
  import Zap from '@lucide/svelte/icons/zap';
  import { t } from '../../features/locale/language';
  import { reasoningLabel } from '../../features/locale/reasoningLabel';
  import { cachedHarnessModels, harnessModels, workspaceModel } from '../../host-api/harnessModels';
  import type { HarnessCatalogModel } from '../../../../../contracts/harness-models-v18';
  import type { PermissionMode } from '../../../../../contracts/workspace-v15';
  import type { FusionRoleNameV1, FusionRoleV1, FusionSidekickChangeKindV1 } from '../../host-api/fusionClient';
  import { Spinner } from '../../lib/ui';
  import { harnessMeta } from '../harnessMeta';
  import { nanoAccount } from '../nano/nanoAccount.svelte';
  import ModelPicker, { type ModelOption } from '../shell/ModelPicker.svelte';
  import { errorMessage } from '../workspaceStore.svelte';
  import { FUSION_LEADS, FUSION_PERMISSION_CHOICES, FUSION_SIDEKICKS, withHarness, withModel, withPermission, withServiceTier, withThinkingLevel } from './fusionPair';
  import { roleLabel, type RefusalCopy } from './fusionCopy';

  /**
   * One column of the pair picker: harness, model and permission mode of the
   * lead or the sidekick. The model list is the harness's own native catalog.
   */
  interface Props {
    role: FusionRoleNameV1;
    value: FusionRoleV1;
    workspaceId: string;
    /** Model catalogs start native processes; they load only for a trusted project. */
    modelsEnabled: boolean;
    harnesses: readonly FusionHarnessOption[];
    disabled: boolean;
    editing?: FusionSidekickChangeKindV1 | undefined;
    catalogValid?: boolean;
    /** The host's refusal when it concerns this role. */
    refusal: RefusalCopy | undefined;
    onChange: (next: FusionRoleV1) => void;
  }
  let { role, value, workspaceId, modelsEnabled, harnesses, disabled, editing, catalogValid = $bindable(false), refusal, onChange }: Props = $props();

  const uid = $props.id();
  const kinds: readonly HarnessKind[] = $derived(role === 'lead' ? FUSION_LEADS : FUSION_SIDEKICKS);
  const options = $derived<FusionHarnessOption[]>(
    kinds.map((kind) => harnesses.find((item) => item.kind === kind) ?? { kind, name: harnessMeta(kind).label, available: false }),
  );
  const selectedHarness = $derived(value.harness);
  const current = $derived(options.find((item) => item.kind === selectedHarness));
  const harnessAvailable = $derived(current?.available === true);

  let models = $state.raw<HarnessCatalogModel[]>([]);
  let loading = $state(false);
  let catalogReady = $state(false);
  let loadError = $state('');

  $effect(() => {
    const id = workspaceId;
    const kind = selectedHarness;
    const enabled = modelsEnabled && harnessAvailable;
    // The Nano catalog is account state: a sign-in, a plan or a credit change loads it again.
    if (kind === 'nano') void nanoAccount.catalogRevision;
    models = [];
    loadError = '';
    loading = false;
    catalogReady = false;
    if (!id || !enabled) {
      catalogReady = true;
      return;
    }
    let cancelled = false;
    loading = true;
    const show = (result: { models: HarnessCatalogModel[] }): void => {
      if (!cancelled) {
        models = result.models;
        catalogReady = true;
      }
    };
    const request = { workspaceId: id, harness: kind };
    const listing = editing ? harnessModels(request, true) : cachedHarnessModels(
      request,
      {
        onFresh: show,
        onError: (error) => {
          if (!cancelled) {
            loadError = errorMessage(error);
            catalogReady = true;
          }
        },
      },
    );
    listing.then(show)
      .catch((error: unknown) => {
        if (!cancelled) {
          loadError = errorMessage(error);
          catalogReady = true;
        }
      })
      .finally(() => {
        if (!cancelled) loading = false;
      });
    return () => {
      cancelled = true;
    };
  });

  const keyOf = (model: { provider?: string | null | undefined; id: string }): string => JSON.stringify([model.provider ?? null, model.id]);
  const modelOptions = $derived<ModelOption[]>(
    models.map((item) => ({
      key: keyOf(item),
      name: item.name,
      id: item.id,
      ...(item.provider ? { provider: item.provider } : {}),
      reasoning: Boolean(item.thinkingLevels?.length),
      fast: false,
    })),
  );
  const modelKey = $derived(value.model ? keyOf(value.model) : '');
  const selectedModel = $derived(models.find((item) => keyOf(item) === modelKey));
  const levels = $derived(selectedModel?.thinkingLevels ?? value.model?.thinkingLevels ?? []);
  const fastAvailable = $derived(Boolean(selectedModel?.supportsFast));
  const fast = $derived(value.serviceTier === 'fast');
  const missingModel = $derived(catalogReady && modelsEnabled && current?.available === true && !loadError && Boolean(value.model) && !selectedModel);
  const invalidReasoning = $derived(Boolean(value.thinkingLevel && selectedModel && !selectedModel.thinkingLevels?.includes(value.thinkingLevel)));

  $effect(() => {
    catalogValid = catalogReady && !loadError && current?.available === true
      && !missingModel && !invalidReasoning && (editing !== 'model' || selectedModel !== undefined);
  });

  $effect(() => {
    if (catalogReady && selectedModel && value.serviceTier === 'fast' && !fastAvailable) onChange(withServiceTier(value, false));
  });

  function chooseModel(key: string): void {
    if (key === '') return onChange(withModel(value, undefined, false));
    const found = models.find((item) => keyOf(item) === key);
    if (found) onChange(withModel(value, workspaceModel(found), Boolean(found.supportsFast)));
  }
</script>

<section class="role" class:role--refused={refusal !== undefined} aria-labelledby="{uid}-title">
  <h3 id="{uid}-title">{$t(roleLabel(role))}</h3>

  {#if editing !== 'model'}<div class="field">
    <label for="{uid}-harness">{$t('Harness')}</label>
    <select
      id="{uid}-harness"
      class="select"
      value={value.harness}
      {disabled}
      aria-invalid={refusal !== undefined}
      aria-describedby={refusal ? `${uid}-refusal` : undefined}
      onchange={(event) => onChange(withHarness(value, event.currentTarget.value as HarnessKind))}
    >
      {#each options as option (option.kind)}
        <option value={option.kind} disabled={!option.available && option.kind !== value.harness}>
          {option.name}{option.available ? '' : ` — ${$t(option.reason ?? 'Not available')}`}
        </option>
      {/each}
    </select>
  </div>{/if}

  <div class="field">
    <span class="label" id="{uid}-model-label">{$t('Model')}</span>
    <ModelPicker
      models={modelOptions}
      harness={value.harness}
      value={modelKey}
      defaultOption={editing !== 'model'}
      {loading}
      error={loadError}
      {levels}
      level={value.thinkingLevel ?? ''}
      levelDefault={editing !== 'model' || invalidReasoning}
      {fastAvailable}
      {fast}
      busy={disabled || loading}
      hint={value.model ? $t('This model has no reasoning options.') : $t('Pick a model to tune reasoning.')}
      width={340}
      onModel={chooseModel}
      onLevel={(level) => onChange(withThinkingLevel(value, level))}
      onFast={(enabled) => onChange(withServiceTier(value, enabled))}
    >
      {#snippet trigger(props)}
        <button type="button" class="model" {...props} {disabled} aria-labelledby="{uid}-model-label {uid}-model">
          {#if loading}<Spinner size={12} />{:else}<Brain size={14} />{/if}
          <span id="{uid}-model">{value.model?.name ?? $t('Default model')}</span>
          {#if value.thinkingLevel}<span class="model__sub">{reasoningLabel(value.thinkingLevel, $t)}</span>{/if}
          {#if fast}<Zap size={12} />{/if}
        </button>
      {/snippet}
    </ModelPicker>
    {#if missingModel}<p class="hint" role="status">{$t('This model is missing from the current catalog. Choose another model.')}</p>{/if}
    {#if invalidReasoning}<p class="hint" role="status">{$t('Choose a reasoning level offered by this model.')}</p>{/if}
  </div>

  {#if editing !== 'model'}<div class="field">
    <label for="{uid}-permission">{$t('Permissions')}</label>
    <select
      id="{uid}-permission"
      class="select"
      value={value.permissionMode}
      {disabled}
      aria-invalid={refusal !== undefined}
      aria-describedby={refusal ? `${uid}-refusal` : undefined}
      onchange={(event) => onChange(withPermission(value, event.currentTarget.value as PermissionMode))}
    >
      {#each FUSION_PERMISSION_CHOICES as choice (choice.value)}
        <option value={choice.value}>{$t(choice.label)}</option>
      {/each}
    </select>
    <p class="hint">{$t(FUSION_PERMISSION_CHOICES.find((choice) => choice.value === value.permissionMode)?.description ?? '')}</p>
  </div>{/if}

  {#if refusal}
    <div class="refusal" id="{uid}-refusal">
      <strong>{$t(refusal.title)}</strong>
      <span>{$t(refusal.hint)}</span>
    </div>
  {/if}
</section>

<style>
  .role {
    display: grid;
    align-content: start;
    gap: var(--piui-space-3);
    min-width: 0;
    padding: var(--piui-space-3);
    border: 1px solid var(--piui-border-subtle);
    border-top: 2px solid var(--piui-decoration-primary);
    border-radius: var(--piui-radius-sm);
    background: var(--piui-surface-1);
  }
  .role:nth-of-type(2) {
    border-top-color: var(--piui-decoration-secondary);
  }
  .role--refused {
    border-color: var(--piui-danger-border);
  }
  h3 {
    margin: 0;
    color: var(--piui-text-muted);
    font-size: 10px;
    font-weight: var(--piui-weight-semibold);
    letter-spacing: 0.14em;
    text-transform: uppercase;
  }
  .field {
    display: grid;
    gap: 4px;
    min-width: 0;
  }
  label,
  .label {
    color: var(--piui-text-muted);
    font-size: var(--piui-text-sm);
  }
  .select,
  .model {
    width: 100%;
    min-width: 0;
    height: var(--piui-control-sm, 28px);
    padding: 0 8px;
    border: 1px solid var(--piui-border);
    border-radius: var(--piui-radius-sm);
    background: var(--piui-bg);
    color: var(--piui-text);
    font-size: var(--piui-text-sm);
  }
  .select option {
    background: var(--piui-bg-raised);
    color: var(--piui-text);
  }
  .select:focus-visible,
  .model:focus-visible {
    outline: 2px solid var(--piui-focus);
    outline-offset: 1px;
  }
  .select:disabled,
  .model:disabled {
    opacity: 0.5;
  }
  .model {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    text-align: left;
    white-space: nowrap;
  }
  .model span {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .model__sub {
    color: var(--piui-text-disabled);
  }
  .hint {
    margin: 0;
    color: var(--piui-text-disabled);
    font-size: var(--piui-text-xs);
  }
  .refusal {
    display: grid;
    gap: 2px;
    padding: 6px 10px;
    border: 1px solid var(--piui-danger-border);
    border-radius: var(--piui-radius-sm);
    background: var(--piui-danger-surface);
    color: var(--piui-danger-text);
    font-size: var(--piui-text-sm);
  }
</style>
