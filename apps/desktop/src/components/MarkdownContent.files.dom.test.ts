// @vitest-environment jsdom
import { createRequire } from 'node:module';
import { dirname, join } from 'node:path';
import { writable } from 'svelte/store';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ConversationChatFiles } from '../shared/conversation/context';

// Vitest resolves `svelte` to its server build, which cannot mount: take the browser one.
vi.mock('svelte', () => import(/* @vite-ignore */ join(dirname(createRequire(import.meta.url).resolve('svelte/package.json')), 'src/index-client.js')));
vi.mock('../lib/ui', () => ({ toasts: { success: vi.fn(), error: vi.fn() } }));

const { flushSync, mount, unmount } = await import('svelte');
const { default: Harness } = await import('./testing/MarkdownFilesHarness.svelte');
const { toasts } = await import('../lib/ui');

const settle = async (): Promise<void> => {
  // A macrotask lets every pending promise of the look-up chain finish before the next flush.
  await new Promise<void>((resolve) => setTimeout(resolve, 0));
  flushSync();
};

const EXCEL = '[Скачать Excel](out/report.xlsx)';
const REPORT = { id: 'f1', name: 'report.xlsx' };
const PHOTO = { id: 'p1', name: 'photo.png' };

function chatFiles(patch: Partial<ConversationChatFiles> = {}): { [Key in keyof ConversationChatFiles]: ReturnType<typeof vi.fn> } {
  return {
    enabled: vi.fn().mockReturnValue(true),
    find: vi.fn().mockResolvedValue(null),
    save: vi.fn().mockResolvedValue(undefined),
    image: vi.fn().mockResolvedValue(null),
    ...patch,
  } as { [Key in keyof ConversationChatFiles]: ReturnType<typeof vi.fn> };
}

let target: HTMLElement;
let app: ReturnType<typeof mount> | undefined;
const message = writable({ source: '', streaming: false, filesEnabled: true });
const clipboard = { writeText: vi.fn().mockResolvedValue(undefined) };

beforeEach(() => {
  vi.clearAllMocks();
  target = document.createElement('div');
  document.body.append(target);
  Object.defineProperty(navigator, 'clipboard', { value: clipboard, configurable: true });
});
afterEach(() => {
  if (app) unmount(app);
  app = undefined;
  target.remove();
});

async function show(source: string, files: ConversationChatFiles | undefined, streaming = false): Promise<void> {
  message.set({ source, streaming, filesEnabled: true });
  app = mount(Harness, { target, props: { message, files } });
  await settle();
}

describe('a local file named in an answer', () => {
  it('resolves a text link only on activation and saves by id from the keyboard', async () => {
    const files = chatFiles({ find: vi.fn().mockResolvedValue(REPORT) });
    await show(EXCEL, files);
    expect(files.find).not.toHaveBeenCalled();
    const link = target.querySelector<HTMLElement>('.local-link');
    expect(link?.textContent).toBe('Скачать Excel');
    expect(link?.getAttribute('aria-label')).toBe('Save or copy out/report.xlsx');
    link?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    // Repeated activation while the lookup is pending cannot start another dialog.
    link?.click();
    await settle();
    expect(files.find).toHaveBeenCalledExactlyOnceWith('out/report.xlsx');
    expect(files.save).toHaveBeenCalledExactlyOnceWith('f1');
    expect(clipboard.writeText).not.toHaveBeenCalled();
  });

  it('stays copyable text when the host has no such file, and never claims it is saved', async () => {
    const files = chatFiles();
    await show(EXCEL, files);
    expect(target.querySelector('.file-link')).toBeNull();
    const text = target.querySelector<HTMLElement>('.local-link');
    expect(text?.textContent).toBe('Скачать Excel');
    text?.click();
    await settle();
    expect(files.find).toHaveBeenCalledExactlyOnceWith('out/report.xlsx');
    expect(files.save).not.toHaveBeenCalled();
    expect(clipboard.writeText).toHaveBeenCalledWith('out/report.xlsx');
  });

  it('uses plain copy after file actions are disabled and ignores an in-flight lookup', async () => {
    let finish!: (file: typeof REPORT) => void;
    const files = chatFiles({ find: vi.fn().mockReturnValue(new Promise((resolve) => { finish = resolve; })) });
    await show(EXCEL, files);
    target.querySelector<HTMLElement>('.local-link')?.click();
    flushSync(() => message.update((value) => ({ ...value, filesEnabled: false })));
    finish(REPORT);
    await settle();
    expect(files.save).not.toHaveBeenCalled();
    expect(clipboard.writeText).not.toHaveBeenCalled();
    const link = target.querySelector<HTMLElement>('.local-link');
    expect(link?.getAttribute('aria-label')).toBe('Copy out/report.xlsx');
    link?.click();
    await settle();
    expect(files.find).toHaveBeenCalledOnce();
    expect(toasts.success).toHaveBeenCalledExactlyOnceWith('Copied');
    expect(clipboard.writeText).toHaveBeenCalledExactlyOnceWith('out/report.xlsx');
  });

  it.each(['replace', 'unmount'])('drops a pending activation when the message is changed (%s)', async (change) => {
    let finish!: (file: typeof REPORT) => void;
    const files = chatFiles({ find: vi.fn().mockReturnValue(new Promise((resolve) => { finish = resolve; })) });
    await show(EXCEL, files);
    target.querySelector<HTMLElement>('.local-link')?.click();
    if (change === 'replace') flushSync(() => message.update((value) => ({ ...value, source: '[another](out/other.xlsx)' })));
    else {
      unmount(app!);
      app = undefined;
    }
    finish(REPORT);
    await settle();
    expect(files.save).not.toHaveBeenCalled();
    expect(clipboard.writeText).not.toHaveBeenCalled();
  });

  it('never asks the host about a path the model chose: absolute, drive, UNC, scheme or parent folders', async () => {
    const files = chatFiles({ find: vi.fn().mockResolvedValue(REPORT) });
    await show([
      '[a](C:\\Users\\me\\report.xlsx)', '[b](/etc/passwd)', '[c](file:///C:/x.png)', '[d](../x.png)', '[e](sandbox:/mnt/data/x.xlsx)', '![f](<C:\\Users\\me\\photo.png>)',
      '[g](#section)', '[h](out/book.xlsx?download)', '![i](out/shot.png#crop)',
    ].join(' '), files);
    for (const link of target.querySelectorAll<HTMLElement>('.local-link')) link.click();
    await settle();
    expect(files.find).not.toHaveBeenCalled();
    expect(files.image).not.toHaveBeenCalled();
    expect(target.querySelector('.file-link')).toBeNull();
    expect(target.querySelector('.picture')).toBeNull();
  });

  it('shows a picture the host proved is an image, and gives its memory back when the answer goes', async () => {
    const release = vi.fn();
    const files = chatFiles({
      find: vi.fn().mockResolvedValue(PHOTO),
      image: vi.fn().mockResolvedValue({ src: 'blob:photo', release }),
    });
    await show('![A photo of a cat](out/photo.png)', files);
    const image = target.querySelector<HTMLImageElement>('.picture img');
    expect(image?.getAttribute('src')).toBe('blob:photo');
    expect(image?.getAttribute('alt')).toBe('A photo of a cat');
    expect(files.find).toHaveBeenCalledExactlyOnceWith('out/photo.png');
    expect(files.image).toHaveBeenCalledExactlyOnceWith(PHOTO, expect.any(AbortSignal));
    unmount(app!);
    app = undefined;
    expect(release).toHaveBeenCalledOnce();
  });

  it('releases a corrupt image immediately and keeps its save action', async () => {
    const release = vi.fn();
    const files = chatFiles({
      find: vi.fn().mockResolvedValue(PHOTO),
      image: vi.fn().mockResolvedValue({ src: 'blob:corrupt', release }),
    });
    await show('![Photo](out/photo.png)', files);
    target.querySelector('.picture img')?.dispatchEvent(new Event('error'));
    await settle();
    expect(release).toHaveBeenCalledOnce();
    expect(target.querySelector('.picture')).toBeNull();
    target.querySelector<HTMLElement>('.file-link')?.click();
    await settle();
    expect(files.save).toHaveBeenCalledExactlyOnceWith(PHOTO.id);
  });

  it('shares the pending image lookup when its placeholder is activated', async () => {
    let finish!: (file: typeof PHOTO) => void;
    const files = chatFiles({ find: vi.fn().mockReturnValue(new Promise((resolve) => { finish = resolve; })) });
    await show('![Photo](out/photo.png)', files);
    target.querySelector<HTMLElement>('.local-link')?.click();
    finish(PHOTO);
    await settle();
    expect(files.find).toHaveBeenCalledExactlyOnceWith('out/photo.png');
    expect(files.image).toHaveBeenCalledExactlyOnceWith(PHOTO, expect.any(AbortSignal));
    expect(files.save).toHaveBeenCalledExactlyOnceWith(PHOTO.id);
  });

  it('does not draw a picture for a plain link to an image, and falls back to a saveable file when it cannot be shown', async () => {
    const files = chatFiles({
      find: vi.fn().mockResolvedValue(PHOTO),
      image: vi.fn().mockRejectedValue(new Error('This file cannot be shown inline')),
    });
    await show('[the photo](out/photo.png) and ![shot](out/shot.png)', files);
    expect(files.find).toHaveBeenCalledExactlyOnceWith('out/shot.png');
    expect(files.image).toHaveBeenCalledExactlyOnceWith(PHOTO, expect.any(AbortSignal));
    expect(target.querySelector('.picture')).toBeNull();
    expect(target.querySelector('.local-link')?.textContent).toBe('the photo');
    expect(target.querySelector('.file-link')?.textContent).toBe('shot');
  });

  it('leaves a name as text where the owner offers no chat files, while the text is still arriving, and when the host refuses', async () => {
    await show(EXCEL, undefined);
    expect(target.querySelector('.local-link')?.getAttribute('aria-label')).toBe('Copy out/report.xlsx');
    unmount(app!);
    const streamed = chatFiles();
    await show(EXCEL, streamed, true);
    target.querySelector<HTMLElement>('.local-link')?.click();
    await settle();
    expect(streamed.find).not.toHaveBeenCalled();
    unmount(app!);
    const refused = chatFiles({ find: vi.fn().mockRejectedValue(new Error('refused')) });
    await show(EXCEL, refused);
    target.querySelector<HTMLElement>('.local-link')?.click();
    await settle();
    expect(target.querySelector('.file-link')).toBeNull();
    expect(target.querySelector('.local-link')?.textContent).toBe('Скачать Excel');
  });

  it('keeps only the outer action for linked images', async () => {
    const files = chatFiles({ find: vi.fn().mockResolvedValue(REPORT) });
    await show('[**![spreadsheet](out/shot.png)**](out/report.xlsx)', files);
    const action = target.querySelector<HTMLElement>('[role="button"]');
    expect(action?.textContent).toBe('spreadsheet');
    expect(action?.querySelector('strong')).not.toBeNull();
    expect(action?.querySelector('[tabindex]')).toBeNull();
    action?.click();
    await settle();
    expect(files.find).toHaveBeenCalledExactlyOnceWith('out/report.xlsx');
    expect(files.image).not.toHaveBeenCalled();
    expect(files.save).toHaveBeenCalledExactlyOnceWith(REPORT.id);
  });

  it('keeps web links as they were: the host opens them, nothing here looks them up as files', async () => {
    const files = chatFiles();
    await show('[site](https://example.invalid/report.xlsx)', files);
    expect(files.find).not.toHaveBeenCalled();
    expect(target.querySelector('.safe-link')?.textContent).toBe('site');
  });
});
