import { MediaQuery } from 'svelte/reactivity';
import { remoteMode } from './remoteMode';

const phoneWidth = new MediaQuery('(max-width: 640px)');

/** Matches the paired-device phone layout, including resizes and orientation changes. */
export const remotePhone = {
  get current(): boolean { return remoteMode && phoneWidth.current; },
};
