import type { PluginPermission } from '../../../../../contracts/piui-plugin-v2';
import type { PluginBackendState, PluginLogEvent } from '../../../../../contracts/plugins-v1';

/**
 * Plain words for every plugin permission, shown in the trust review and in
 * Settings → Plugins (English source strings of the locale catalog). A detail
 * appears only where it limits or widens what the label says.
 */
export const PERMISSION_TEXT: Readonly<Record<PluginPermission, { label: string; detail?: string }>> = {
  commands: { label: 'Add commands to the command palette and the message box' },
  'ui.panel': { label: 'Show panels in chat details' },
  'ui.settings': { label: 'Keep its own settings in Nano Desktop' },
  'ui.status': { label: 'Show items in the status bar' },
  'ui.renderer': {
    label: 'Show its own view of chat tool activity',
    detail: 'Sees the output of the tools it names.',
  },
  'node.run': { label: 'Run its own pipeline nodes' },
  'acp.agents': {
    label: 'Add ACP agents to Settings → Harnesses',
    detail: 'Each agent runs only after you trust its exact command line there.',
  },
  'mcp.tools': {
    label: 'Offer MCP tools to chats',
    detail: 'Only after you turn a tool server on, and only in new Claude Code, Hermes and ACP agent chats.',
  },
  'chat.read': {
    label: 'See the title of the open chat',
    detail: 'Never the messages.',
  },
  notifications: { label: 'Show notices' },
  'project.read': { label: 'Read files in your project folder' },
  'project.write': { label: 'Change files in your project folder' },
  network: { label: 'Use the network' },
};

export const BACKEND_STATE_TEXT: Readonly<Record<PluginBackendState, string>> = {
  stopped: 'Starts when needed',
  starting: 'Starting…',
  running: 'Running',
  crashed: 'Stopped unexpectedly; restarts on next use',
  'crash-loop': 'Keeps stopping; restart it to try again',
  unavailable: 'Node.js was not found',
  unsupported: 'Node.js is too old to limit it; install Node.js 22.13 or later',
};

export const LOG_TEXT: Readonly<Record<PluginLogEvent, string>> = {
  installed: 'Installed',
  updated: 'Updated',
  enabled: 'Enabled',
  disabled: 'Disabled',
  reloaded: 'Reloaded from its folder',
  'verification-failed': 'Did not pass the start-up check',
  'backend-started': 'Backend started',
  'backend-stopped': 'Backend stopped',
  'backend-crashed': 'Backend stopped unexpectedly',
  'backend-timeout': 'Backend did not answer in time and was stopped',
  'backend-protocol': 'Backend sent something Nano Desktop does not accept and was stopped',
  'backend-start-failed': 'Backend could not start',
  'crash-loop': 'Backend kept stopping; automatic restarts paused',
};

/** A short, readable size. */
export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

/** The command line as one readable string (display only; never run). */
export function commandLineText(line: { program: string; args: readonly string[] }): string {
  const quote = (value: string) => (/[\s"]/.test(value) ? `"${value.replaceAll('"', '\\"')}"` : value);
  return [line.program, ...line.args].map(quote).join(' ');
}
