import { describe, expect, it } from 'vitest';
import { translate } from '../../features/locale/language';

/** Visible copy of the trigger screens (dialogs, labels, settings, notices). */
const COPY = [
  // Run a pipeline from a chat
  'Run a saved pipeline of this project', 'Run pipeline…', 'Run a pipeline', 'Saved pipelines', 'Next…', 'Start run', 'Cancel',
  'Open a chat in a project first, then run one of its pipelines.', 'This project folder is missing.',
  'Trust this folder from the sidebar to run its pipelines.', 'Safe mode keeps runs read-only.',
  'This project has no saved pipelines yet. Build one in Pipelines first.',
  'Run started: {0}', 'Open run', 'Could not start the run',
  'This pipeline is no longer saved. Choose another one.',
  // Run header
  'Started by {0}', 'Started by {0} after run', 'Open run {0}', 'Started by {0} when files changed', 'chained run {0} of {1}',
  'Started from a chat',
  // Automations
  'Pause all', 'Resume automations', 'All automations are paused.',
  'Watching project files', 'Waiting for {0} to finish', 'Pipeline to run',
  'On a schedule', 'After an event', 'Event', 'When a pipeline finishes', 'When files change', 'Pipeline to wait for',
  'Start when that pipeline', 'Succeeds', 'Fails', 'Is stopped', 'Files to watch', 'Ignore', 'optional', 'seconds',
  'Wait until files are quiet for', 'Each run starts the next one, up to 3 automatic runs in a row.',
  'If Nano Desktop was closed or paused at that time',
  // Background mode and tray
  'Background', 'Keep running in the tray when the window is closed',
  'Start Nano Desktop when I sign in to Windows', 'Start Nano Desktop when I sign in', 'Not available in this build.',
  'Pause all automations',
  'Safe mode keeps background settings read-only.', 'Open Nano Desktop', 'Quit Nano Desktop', 'Nano Desktop (automations paused)',
];

describe('trigger screens in Russian', () => {
  it('translate every visible string', () => {
    const missing = COPY.filter((value) => translate(value, 'ru') === value);
    expect(missing).toEqual([]);
  });
});
