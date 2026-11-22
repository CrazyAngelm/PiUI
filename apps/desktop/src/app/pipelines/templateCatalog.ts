/**
 * Names of the starter topologies, kept apart from the graph builders in
 * `templates.ts` so that menus can list them without loading the builders.
 */
export type TemplateId = 'chain' | 'parallel' | 'orchestrator' | 'review' | 'router';

export interface TemplateInfo {
  id: TemplateId;
  title: string;
}

export const TEMPLATES: readonly TemplateInfo[] = [
  { id: 'chain', title: 'Chain' },
  { id: 'parallel', title: 'Parallel research' },
  { id: 'orchestrator', title: 'Orchestrator and helpers' },
  { id: 'review', title: 'Review loop' },
  { id: 'router', title: 'Classify and route' },
];
