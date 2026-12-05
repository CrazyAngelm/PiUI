import { getContext, setContext, type Component } from 'svelte';
import type { ChatFileV1 } from '../../../../../contracts/chat-files-v1';
import type { TimelineBlock } from '../../host-api/types';

export interface ConversationRenderer {
  key: string;
  title: string;
  source: string;
  component: Component<{ block: TimelineBlock; onFailure: () => void }>;
}

/**
 * The files of one chat that a message may name (ADR-074). The host alone says whether a name is a file
 * of this chat; the message supplies the name only, never a path to open.
 */
export interface ConversationChatFiles {
  /** Read live so a chat can fall back to copy-only links when file actions are disabled. */
  enabled: () => boolean;
  /** The file a name or project-relative path points to, `null` when the host has none. Rejects when the name is refused. */
  find: (name: string) => Promise<ChatFileV1 | null>;
  /** The Save as flow of the host for a file id `find` returned. It reports its own failures. */
  save: (fileId: string) => Promise<void>;
  /** A `blob:` URL for an image the host proved is one; `null` when there is none. `release` gives its memory back. */
  image: (file: ChatFileV1, signal: AbortSignal) => Promise<{ src: string; release: () => void } | null>;
}

export interface ConversationPresentation {
  notify: (level: 'success' | 'error', message: string) => void;
  /** The chat's optional port for resolving, previewing and saving local file mentions. */
  chatFiles?: ConversationChatFiles;
  /** Only the native wrapper supplies trusted native plugin frames. */
  renderer?: (block: TimelineBlock) => ConversationRenderer | undefined;
  /**
   * Opens an `http(s)` address from a message in the system browser. Only the host may do that:
   * resolve `false` (or reject) when it cannot, and the address is copied instead.
   */
  openLink?: (url: string) => Promise<boolean>;
}

const PRESENTATION_CONTEXT = Symbol('piui.conversation.presentation');
const plain: ConversationPresentation = { notify() {} };
export function setConversationPresentation(value: ConversationPresentation): void { setContext(PRESENTATION_CONTEXT, value); }
export function useConversationPresentation(): ConversationPresentation { return getContext<ConversationPresentation | undefined>(PRESENTATION_CONTEXT) ?? plain; }
