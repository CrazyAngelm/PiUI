<script lang="ts">
  import { untrack } from 'svelte';
  import type { Readable } from 'svelte/store';
  import { setConversationPresentation, type ConversationChatFiles } from '../../shared/conversation/context';
  import MarkdownContent from '../MarkdownContent.svelte';

  let { message, files }: {
    message: Readable<{ source: string; streaming: boolean; filesEnabled: boolean }>;
    files: ConversationChatFiles | undefined;
  } = $props();
  const port = untrack(() => files);
  setConversationPresentation({
    notify() {},
    chatFiles: port === undefined ? undefined : { ...port, enabled: () => $message.filesEnabled && port.enabled() },
  });
</script>

<MarkdownContent source={$message.source} streaming={$message.streaming} />
