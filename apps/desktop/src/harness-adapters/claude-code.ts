import { COMPOSER_SUPPORT } from './composer';
import type { HarnessConfiguration } from './types';

/**
 * Claude Code on the user's own Claude subscription (ADR-029). Presentation
 * metadata only: the host enforces every setting before a native start.
 *
 * - Effort levels are the adapter's vocabulary; the native model catalog
 *   decides which of them a selected model supports.
 * - Fast mode is never offered: it can use paid extra usage.
 * - Tools restrict Claude Code's built-in set (`--tools`). User MCP servers,
 *   skills and plugins come from the user's own Claude Code configuration and
 *   cannot be overridden per session; a tool policy excludes user MCP servers.
 *   Managed runs always disable the native Agent tool and delegate through the
 *   PiUI coordinator instead.
 * - Permission presets are Claude Code's own permission engine, not an OS
 *   sandbox (see `limitations`).
 */
export const claudeCodeConfiguration: HarnessConfiguration = {
  name: 'Claude Code', reasoningExamples: ['low', 'medium', 'high', 'xhigh', 'max'], speed: false, basePrompt: false,
  permissionModes: ['native', 'read-only', 'workspace-write', 'full-access'], defaultPermission: 'read-only',
  resourceKinds: [], skillIdentifier: 'name',
  nativeTools: [
    'AskUserQuestion', 'Bash', 'Edit', 'ExitPlanMode', 'Glob', 'Grep', 'NotebookEdit', 'PowerShell', 'Read', 'Skill',
    'TaskOutput', 'TaskStop', 'TodoWrite', 'WebFetch', 'WebSearch', 'Write', 'workspace',
  ],
  filesystemSandbox: false, networkAccess: false,
  oneShot: {
    tools: 'disabled',
  },
  composer: COMPOSER_SUPPORT['claude-code'],
  limitations: [
    'Read-only and workspace-write only deny permission prompts, so prompted tools such as Bash do not run. This is not a sandbox.',
    'Skills, MCP servers and plugins come from your Claude Code settings; they cannot be switched per agent.',
    'Without a sign-in a step fails before it starts: run `claude` and use /login.',
  ],
};

/** Effort values the Claude Code adapter accepts at all. */
export const CLAUDE_CODE_EFFORT_LEVELS: readonly string[] = claudeCodeConfiguration.reasoningExamples;
