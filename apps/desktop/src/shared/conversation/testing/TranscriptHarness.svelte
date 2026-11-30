<script lang="ts">
  import { Tooltip } from 'bits-ui';
  import type { TimelineBlock } from '../../../host-api/types';
  import ConversationTranscript from '../ConversationTranscript.svelte';

  interface Props {
    blocks: TimelineBlock[];
    running?: boolean;
    positionStore?: { read(key: string): undefined; write(key: string, value: { top: number; following: boolean }): void };
  }
  let { blocks, running = false, positionStore }: Props = $props();
</script>

<!-- The transcript's buttons need the tooltip provider the app shell supplies. -->
<Tooltip.Provider>
  <ConversationTranscript {blocks} {running} loading={false} sessionKey="chat" agentLabel="Pi" {positionStore} />
</Tooltip.Provider>
