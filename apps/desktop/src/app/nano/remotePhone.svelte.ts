import { MediaQuery } from 'svelte/reactivity';
import { remoteMode } from './remoteMode';

/** The browser keeps tracking resizes; the desktop has no phone-only controls. */
export const remotePhone = remoteMode ? new MediaQuery('(max-width: 640px)') : undefined;
