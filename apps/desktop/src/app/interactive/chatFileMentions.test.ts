import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ChatFileV1 } from '../../../../../contracts/chat-files-v1';
import { MediaGate } from '../chat/files/mediaGate';
import { chatFileMentions } from './chatFileMentions';

const file = (patch: Partial<ChatFileV1> = {}): ChatFileV1 => ({
  id: 'f1', blockId: '', name: 'report.xlsx', kind: 'file', origin: 'returned',
  openable: false, previewable: false, revealable: true, ...patch,
});
const photo = file({ id: 'p1', name: 'photo.png', kind: 'image', mediaType: 'image/png', size: 3, previewable: true });
const preview = { mediaType: 'image/png', data: 'AQID' };

let counter = 0;
const createObjectURL = vi.fn(() => `blob:mention-${++counter}`);
const revokeObjectURL = vi.fn();
beforeEach(() => {
  counter = 0;
  createObjectURL.mockClear();
  revokeObjectURL.mockClear();
  vi.stubGlobal('URL', Object.assign(function URLStub() {}, { createObjectURL, revokeObjectURL }));
});
afterEach(() => { vi.unstubAllGlobals(); });

function setup(enabled = true) {
  const source = { resolve: vi.fn(), preview: vi.fn() };
  const save = vi.fn().mockResolvedValue(undefined);
  const access = { enabled, hasSave: true };
  const gate = new MediaGate();
  const mentions = chatFileMentions({
    source,
    enabled: () => access.enabled,
    save: () => access.hasSave ? save : undefined,
    gate,
  });
  return { source, save, access, gate, mentions };
}

describe('names in an answer resolved through the chat files', () => {
  it('finds a file the host knows by name only and saves it through the host by id', async () => {
    const { source, save, mentions } = setup();
    source.resolve.mockResolvedValue(file());
    expect(await mentions.find('out/report.xlsx')).toEqual(file());
    expect(source.resolve).toHaveBeenCalledWith('out/report.xlsx');
    await mentions.save('f1');
    expect(save).toHaveBeenCalledWith('f1');
  });

  it('finds nothing for a file the host does not have or that has gone', async () => {
    const { source, mentions } = setup();
    source.resolve.mockResolvedValueOnce(null).mockResolvedValueOnce(file({ unavailable: true }));
    expect(await mentions.find('missing.xlsx')).toBeNull();
    expect(await mentions.find('gone.xlsx')).toBeNull();
  });

  it('lets a refusal of the host through, so a name it will not serve is never shown as a file', async () => {
    const { source, mentions } = setup();
    source.resolve.mockRejectedValue(new Error('refused'));
    await expect(mentions.find('x.png')).rejects.toThrow('refused');
  });

  it('asks nothing of the host where files are off (safe mode, no chat)', async () => {
    const { source, mentions, save } = setup(false);
    expect(await mentions.find('report.xlsx')).toBeNull();
    expect(await mentions.image(photo, new AbortController().signal)).toBeNull();
    await mentions.save('f1');
    expect(source.resolve).not.toHaveBeenCalled();
    expect(source.preview).not.toHaveBeenCalled();
    expect(save).not.toHaveBeenCalled();
  });

  it('drops a pending lookup and refuses a save when the action is withdrawn', async () => {
    const { source, access, mentions, save } = setup();
    source.resolve.mockResolvedValue(file());
    const pending = mentions.find('report.xlsx');
    access.hasSave = false;
    expect(mentions.enabled()).toBe(false);
    expect(await pending).toBeNull();
    await mentions.save('f1');
    expect(save).not.toHaveBeenCalled();
  });

  it('allows only one Save as dialog at a time for the chat', async () => {
    const { mentions, save } = setup();
    let finish!: () => void;
    save.mockReturnValueOnce(new Promise<void>((resolve) => { finish = resolve; }));
    const first = mentions.save('f1');
    await mentions.save('f2');
    expect(save).toHaveBeenCalledExactlyOnceWith('f1');
    finish();
    await first;
    await mentions.save('f2');
    expect(save.mock.calls).toEqual([['f1'], ['f2']]);
  });

  it('previews the looked-up id once per request even when a path keeps its id and size', async () => {
    const { source, gate, mentions } = setup();
    source.resolve.mockResolvedValue(photo);
    source.preview.mockResolvedValueOnce(preview).mockResolvedValue({ ...preview, data: 'AwIB' });
    const signal = new AbortController().signal;
    const found = await mentions.find('out/photo.png');
    expect(found).toEqual(photo);
    const shown = await mentions.image(found!, signal);
    const again = await mentions.image(found!, signal);
    expect(shown?.src).toBe('blob:mention-1');
    expect(again?.src).toBe('blob:mention-2');
    expect(source.resolve).toHaveBeenCalledExactlyOnceWith('out/photo.png');
    expect(source.preview.mock.calls).toEqual([['p1'], ['p1']]);
    expect(gate.heldBytes).toBe(6);
    shown?.release();
    shown?.release();
    expect(gate.heldBytes).toBe(3);
    expect(revokeObjectURL).toHaveBeenCalledExactlyOnceWith('blob:mention-1');
    mentions.dispose();
    expect(gate.heldBytes).toBe(0);
    expect(revokeObjectURL.mock.calls).toEqual([['blob:mention-1'], ['blob:mention-2']]);
  });

  it.each(['disabled', 'aborted', 'disposed'])('drops a preview after its owner becomes %s', async (reason) => {
    const { source, access, gate, mentions } = setup();
    const controller = new AbortController();
    let finish!: (value: typeof preview) => void;
    source.preview.mockReturnValue(new Promise((resolve) => { finish = resolve; }));
    const pending = mentions.image(photo, controller.signal);
    await Promise.resolve();
    expect(source.preview).toHaveBeenCalledExactlyOnceWith(photo.id);
    if (reason === 'disabled') access.enabled = false;
    if (reason === 'aborted') controller.abort();
    if (reason === 'disposed') mentions.dispose();
    finish(preview);
    expect(await pending).toBeNull();
    expect(createObjectURL).not.toHaveBeenCalled();
    expect(gate.heldBytes).toBe(0);
  });

  it('requests no image bytes for a non-image file', async () => {
    const { source, mentions } = setup();
    expect(await mentions.image(file(), new AbortController().signal)).toBeNull();
    expect(source.preview).not.toHaveBeenCalled();
  });
});
