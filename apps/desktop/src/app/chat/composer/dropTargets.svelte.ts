import { listenComposerDrops, setComposerPasteTarget } from '../../../host-api/composerInputsClient';

/**
 * Routes OS file drops to the composer under the Windows pointer or the
 * active composer, and Explorer paste to the composer that has focus.
 * The host keeps the paths and the composer redeems the opaque drop id once.
 * The UI Lab uses HTML image drops.
 */
interface Target {
  readonly accept: (dropId: string) => void;
  readonly field: () => HTMLTextAreaElement | null;
  readonly active: () => boolean;
}

class ComposerDropTargets {
  /** An OS drag with files is over the window. */
  dragging = $state(false);
  private readonly targets: (Target & { readonly token: string })[] = [];
  private listening: Promise<() => void> | undefined;

  private syncPasteTarget(element: EventTarget | null = document.activeElement): void {
    setComposerPasteTarget(this.targets.find((candidate) => candidate.field() === element)?.token ?? null);
  }

  private listen(): void {
    if (this.listening) return;
    document.addEventListener('focusin', (event) => this.syncPasteTarget(event.target));
    document.addEventListener('focusout', (event) => this.syncPasteTarget(event.relatedTarget));
    this.listening = listenComposerDrops((event) => {
      if (event.type === 'enter') this.dragging = (event.count ?? 0) > 0;
      else if (event.type === 'leave') this.dragging = false;
      else {
        this.dragging = false;
        const field = event.position && document.elementFromPoint(event.position[0] / devicePixelRatio, event.position[1] / devicePixelRatio);
        const underPointer = field && this.targets.find((candidate) => {
          const input = candidate.field();
          const pane = input?.closest('[data-pane]') ?? input?.closest('[data-nano-composer="root"]');
          return pane?.contains(field);
        });
        const target = event.type === 'paste'
          ? this.targets.find((candidate) => candidate.token === event.target && candidate.field() === document.activeElement)
          : underPointer || this.targets.filter((candidate) => candidate.active()).at(-1);
        if (target && event.dropId) target.accept(event.dropId);
      }
    }).catch(() => () => undefined);
  }

  /** Registers a mounted composer until the returned function runs. */
  register(target: Target): () => void {
    this.listen();
    const entry = { ...target, token: crypto.randomUUID() };
    this.targets.push(entry);
    this.syncPasteTarget();
    return () => {
      const index = this.targets.indexOf(entry);
      if (index >= 0) this.targets.splice(index, 1);
      this.syncPasteTarget();
    };
  }
}

export const composerDropTargets = new ComposerDropTargets();
