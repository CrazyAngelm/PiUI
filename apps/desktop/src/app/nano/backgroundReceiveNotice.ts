import type { NanoBackgroundReceivedV1 } from '../../../../../contracts/nano-execution-ui-v1';
import { nanoExecution } from '../../host-api/nanoExecutionClient';

const NOTICE_DELAY_MS = 5_000;

/**
 * Listens, well after first paint, for work the host received in the
 * background. Registering the listener makes no host request; the host sends
 * nothing unless the person switched background receiving on.
 */
export function scheduleBackgroundReceiveNotice(onReceived: (received: NanoBackgroundReceivedV1) => void): () => void {
  let stopped = false;
  let stop: (() => void) | undefined;
  const timer = setTimeout(() => {
    void nanoExecution.onBackgroundReceived(onReceived).then(
      (unsubscribe) => {
        if (stopped) unsubscribe();
        else stop = unsubscribe;
      },
      () => undefined,
    );
  }, NOTICE_DELAY_MS);
  return () => {
    stopped = true;
    clearTimeout(timer);
    stop?.();
  };
}
