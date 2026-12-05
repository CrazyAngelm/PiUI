import type { ConversationChatFiles } from '../../shared/conversation/context';
import { MediaGate } from '../chat/files/mediaGate';
import { createInteractiveFiles, type InteractiveFileSource } from './files';

export interface ChatFileMentionOptions {
  /** The chat's files (ADR-074); its session is read at each call. */
  source: InteractiveFileSource;
  /** Read live: false in safe mode, in a view that cannot act on files, or without a chat. */
  enabled: () => boolean;
  /** The view's Save as action (it reports its own result), read live. */
  save: () => ((fileId: string) => Promise<void>) | undefined;
  /** The chat's media budget and transfer queue, shared with its file cards. */
  gate?: MediaGate;
}

/**
 * How a name in an answer's Markdown reaches the chat's files: the host resolves it (a registered file,
 * or a regular file inside the verified project folder), then the file is saved through the host's own
 * dialog or shown from a previewed `blob:`. The name is the only thing sent; no path, no model-chosen
 * location and no URL is opened here, and a name the host does not find stays plain text.
 */
export function chatFileMentions(options: ChatFileMentionOptions): ConversationChatFiles & { dispose(): void } {
  const gate = options.gate ?? new MediaGate();
  const previews = new Set<() => void>();
  let disposed = false;
  let saving = false;
  const enabled = (): boolean => !disposed && options.enabled() && options.save() !== undefined;

  return {
    enabled,
    async find(name) {
      if (!enabled()) return null;
      const file = await options.source.resolve(name);
      if (!enabled() || file?.unavailable === true) return null;
      return file;
    },
    async save(fileId) {
      if (disposed || !options.enabled() || saving) return;
      const save = options.save();
      if (save === undefined) return;
      saving = true;
      try {
        await save(fileId);
      } finally {
        saving = false;
      }
    },
    async image(file, signal) {
      const current = (): boolean => enabled() && !signal.aborted;
      if (!current() || file.kind !== 'image' || !file.previewable || file.unavailable === true) return null;
      // A path can keep its id and size when overwritten. Give each image its own preview lifetime.
      const files = createInteractiveFiles({
        resolve: async () => file,
        async preview(fileId) {
          if (!current()) throw new Error('The image preview was cancelled');
          const preview = await options.source.preview(fileId);
          if (!current()) throw new Error('The image preview was cancelled');
          if (!preview.mediaType.startsWith('image/')) throw new Error('Not an image');
          return preview;
        },
      }, gate);
      const release = (): void => {
        if (!previews.delete(release)) return;
        signal.removeEventListener('abort', release);
        files.dispose();
      };
      previews.add(release);
      signal.addEventListener('abort', release);
      let shown = false;
      try {
        const src = await files.resolve(file.id);
        if (src === null || !current()) return null;
        shown = true;
        return { src, release };
      } catch (error) {
        if (!current()) return null;
        throw error;
      } finally {
        if (!shown) release();
      }
    },
    dispose() {
      disposed = true;
      for (const release of previews) release();
    },
  };
}
