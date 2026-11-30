import type { Locator, Page } from '@playwright/test';
import { expect, test, type Lab } from './fixtures';

/**
 * Composer inputs in the UI Lab: attachments (paperclip, paste, drop),
 * path references, `@` project files, harness `/` commands and `$` skills.
 * The lab's file dialog returns a screenshot and a project PDF; nothing is
 * read from disk and no model turn runs.
 */
const SCREENSHOT = 'iVBORw0KGgoAAAANSUhEUgAAADAAAAAgCAIAAADbtmxLAAAAY0lEQVR4nGPQUtMYVIhhwF0w6qAh76AKDYtBhUYdNPQchJam3rx4RGdEIJchK63IK6EEUd9Bgy6ERh005BxEYaImMrEP5RAaddCQc9BoST3qoGHnoNGSGpuDBhyNOmjUQZQiAPldjjHC8MlzAAAAAElFTkSuQmCC';

function home(page: Page): Locator {
  return page.getByRole('region', { name: 'What should we work on?' });
}

async function openChat(lab: Lab, title: RegExp): Promise<Locator> {
  await lab.chat(title).click();
  const message = lab.page.getByRole('textbox', { name: 'Message' });
  await expect(message).toBeVisible();
  return message;
}

/** Pastes or drops an image file, the way the clipboard or a browser drop delivers it. */
async function deliverImage(page: Page, kind: 'paste' | 'drop', name: string, itemsOnly = false): Promise<void> {
  await page.evaluate(
    ({ kind, name, base64, itemsOnly }) => {
      const bytes = Uint8Array.from(atob(base64), (character) => character.charCodeAt(0));
      const data = new DataTransfer();
      data.items.add(new File([bytes], name, { type: 'image/png' }));
      if (itemsOnly) Object.defineProperty(data, 'files', { value: new DataTransfer().files });
      const input = document.querySelector('textarea[aria-label="Message"]');
      if (!input) throw new Error('No composer');
      if (kind === 'paste') {
        input.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }));
      } else {
        const zone = input.parentElement ?? input;
        zone.dispatchEvent(new DragEvent('dragover', { dataTransfer: data, bubbles: true, cancelable: true }));
        zone.dispatchEvent(new DragEvent('drop', { dataTransfer: data, bubbles: true, cancelable: true }));
      }
    },
    { kind, name, base64: SCREENSHOT, itemsOnly },
  );
}

declare global {
  interface Window {
    composerSendGate?: {
      phase: 'ready' | 'waiting' | 'complete';
      finish: (fail?: boolean) => void;
      restore: () => void;
    };
  }
}

/** Delay the existing owner operation, without replacing its actual Lab path. */
async function holdNewChat(page: Page, kind: 'direct' | 'pipeline' | 'template', position: 'before' | 'after' = 'before'): Promise<void> {
  await page.evaluate(async ({ kind, position }) => {
    type Owner = Partial<Record<'startChat' | 'saveTemplate', (...args: unknown[]) => Promise<unknown>>>;
    const path = kind === 'direct' ? '/src/app/workspaceStore.svelte.ts' : '/src/app/chatPipelines/chatPipelines.svelte.ts';
    const module = await import(/* @vite-ignore */ path) as { WorkspaceStore: { prototype: Owner }; chatPipelines: Owner };
    const owner = kind === 'direct' ? module.WorkspaceStore.prototype : module.chatPipelines;
    const method = kind === 'template' ? 'saveTemplate' : 'startChat';
    const original = owner[method];
    if (!original) throw new Error(`No owner method: ${method}`);
    let finish!: (fail?: boolean) => void;
    const held = new Promise<void>((resolve, reject) => {
      finish = (fail = false) => fail ? reject(new Error('Synthetic delayed start refusal')) : resolve();
    });
    const gate: NonNullable<Window['composerSendGate']> = {
      phase: 'ready', finish, restore: () => { owner[method] = original; delete window.composerSendGate; },
    };
    window.composerSendGate = gate;
    owner[method] = async function (...args: unknown[]) {
      try {
        if (position === 'before') { gate.phase = 'waiting'; await held; }
        const result = await original.apply(this, args);
        if (position === 'after') { gate.phase = 'waiting'; await held; }
        return result;
      } finally { gate.phase = 'complete'; }
    };
  }, { kind, position });
}

async function releaseNewChat(page: Page, fail = false): Promise<void> {
  await page.evaluate((fail) => window.composerSendGate?.finish(fail), fail);
  await expect.poll(() => page.evaluate(() => window.composerSendGate?.phase)).toBe('complete');
  await page.evaluate(() => window.composerSendGate?.restore());
}

test.describe('shared composer owner integration', () => {
  test.beforeEach(async ({ lab, page }) => {
    await lab.open();
    // First paint precedes catalog selection. A clipboard dispatch bypasses
    // the disabled controls, so require the actual fixture project/harness.
    await expect(home(page).getByRole('button', { name: 'Project and permissions: piui', exact: true })).toBeVisible();
    await expect(home(page).getByRole('button', { name: 'Pi', exact: true })).toBeEnabled();
  });
  test('new and existing editors share resizing and IME/newline behavior while keeping native controls', async ({ lab, page }) => {
    const editor = home(page).getByRole('textbox', { name: 'Message' });
    await expect(editor).toHaveAttribute('data-nano-composer', 'editor');
    await expect(home(page).getByRole('button', { name: /^Project and permissions:/ })).toBeVisible();
    await editor.fill('First line');
    const before = await editor.evaluate(input => input.getBoundingClientRect().height);
    await editor.press('Shift+Enter');
    await editor.pressSequentially('Second line');
    await expect(editor).toHaveValue('First line\nSecond line');
    await editor.dispatchEvent('keydown', { key: 'Enter', isComposing: true, bubbles: true, cancelable: true });
    await expect(editor).toHaveValue('First line\nSecond line');
    await expect(home(page)).toBeVisible();
    await editor.fill('Line\n'.repeat(8));
    await expect.poll(() => editor.evaluate(input => input.getBoundingClientRect().height)).toBeGreaterThan(before);

    const reply = await openChat(lab, /Route host calls through one transport/);
    await expect(reply).toHaveAttribute('data-nano-composer', 'editor');
    await reply.fill('Follow-up');
    await reply.press('Shift+Enter');
    await reply.pressSequentially('with details');
    await reply.dispatchEvent('keydown', { key: 'Enter', isComposing: true, bubbles: true, cancelable: true });
    await expect(reply).toHaveValue('Follow-up\nwith details');
    await reply.press('Enter');
    await expect(page.getByRole('region', { name: 'Conversation messages' }).getByText('Follow-up\nwith details')).toBeVisible();
  });

  test('a successful normal start clears its acknowledged Home draft and images', async ({ lab, page }) => {
    await holdNewChat(page, 'direct');
    await home(page).getByRole('textbox', { name: 'Message' }).fill('Acknowledged first message');
    await deliverImage(page, 'paste', 'sent.png');
    await expect(home(page).getByText('sent.png')).toBeVisible();
    await home(page).getByRole('button', { name: 'Start chat' }).click();
    await expect.poll(() => page.evaluate(() => window.composerSendGate?.phase)).toBe('waiting');
    await releaseNewChat(page);
    await lab.nav('New chat').click();
    await expect(home(page).getByRole('textbox', { name: 'Message' })).toHaveValue('');
    await expect(home(page).getByRole('list', { name: 'Attached images' })).toHaveCount(0);
  });

  test('typing and attaching while a direct start is pending preserves the next draft', async ({ lab, page }) => {
    await holdNewChat(page, 'direct');
    const editor = home(page).getByRole('textbox', { name: 'Message' });
    await editor.fill('Captured first message');
    await home(page).getByRole('button', { name: 'Start chat' }).click();
    await expect.poll(() => page.evaluate(() => window.composerSendGate?.phase)).toBe('waiting');
    await editor.fill('My next draft');
    await editor.fill('Captured first message'); // The next draft may deliberately repeat the same words.
    await deliverImage(page, 'paste', 'next.png');
    await expect(home(page).getByText('next.png')).toBeVisible();
    await releaseNewChat(page);
    await lab.nav('New chat').click();
    await expect(home(page).getByRole('textbox', { name: 'Message' })).toHaveValue('Captured first message');
    await expect(home(page).getByRole('list', { name: 'Attached images' }).getByText('next.png')).toBeVisible();
  });

  test('a late acknowledgement cannot clear the same text retyped by a newer Home owner', async ({ lab, page }) => {
    await holdNewChat(page, 'direct', 'after');
    await home(page).getByRole('textbox', { name: 'Message' }).fill('Same words, new draft');
    await home(page).getByRole('button', { name: 'Start chat' }).click();
    await expect.poll(() => page.evaluate(() => window.composerSendGate?.phase)).toBe('waiting');
    await lab.nav('New chat').click();
    const editor = home(page).getByRole('textbox', { name: 'Message' });
    await editor.fill('');
    await editor.fill('Same words, new draft');
    await deliverImage(page, 'paste', 'new-owner.png');
    await expect(home(page).getByText('new-owner.png')).toBeVisible();
    await releaseNewChat(page);
    // Remount once more to prove the authoritative saved draft, not stale DOM.
    await lab.openSettings();
    await lab.nav('New chat').click();
    await expect(home(page).getByRole('textbox', { name: 'Message' })).toHaveValue('Same words, new draft');
    await expect(home(page).getByRole('list', { name: 'Attached images' }).getByText('new-owner.png')).toBeVisible();
  });

  test('an untouched reopened Home clears acknowledged text and claimed images before the next send', async ({ lab, page }) => {
    await holdNewChat(page, 'direct', 'after');
    await home(page).getByRole('textbox', { name: 'Message' }).fill('Consumed first draft');
    await deliverImage(page, 'paste', 'consumed.png');
    await expect(home(page).getByText('consumed.png')).toBeVisible();
    await home(page).getByRole('button', { name: 'Start chat' }).click();
    await expect.poll(() => page.evaluate(() => window.composerSendGate?.phase)).toBe('waiting');
    // The real Lab outbox has claimed the image; its owner's acknowledgement
    // is held. Simply reopening Home must not turn that old draft into an edit.
    await lab.nav('New chat').click();
    await expect(home(page).getByRole('textbox', { name: 'Message' })).toHaveValue('Consumed first draft');
    await expect(home(page).getByText('consumed.png')).toBeVisible();
    await releaseNewChat(page);
    await expect(home(page).getByRole('textbox', { name: 'Message' })).toHaveValue('');
    await expect(home(page).getByRole('list', { name: 'Attached images' })).toHaveCount(0);
    await lab.openSettings();
    await lab.nav('New chat').click();
    await expect(home(page).getByRole('textbox', { name: 'Message' })).toHaveValue('');
    await expect(home(page).getByRole('list', { name: 'Attached images' })).toHaveCount(0);
    await home(page).getByRole('textbox', { name: 'Message' }).fill('Second draft with a fresh image');
    await deliverImage(page, 'paste', 'fresh.png');
    await expect(home(page).getByText('fresh.png')).toBeVisible();
    await home(page).getByRole('button', { name: 'Start chat' }).click();
    const transcript = page.getByRole('region', { name: 'Conversation messages' });
    await expect(transcript.getByText('Second draft with a fresh image')).toBeVisible();
    await expect(transcript.getByRole('list', { name: 'Attached images' }).getByText('Image')).toBeVisible();
  });

  test('a pipeline start acknowledges only its captured draft', async ({ lab, page }) => {
    await home(page).getByRole('button', { name: 'Pi', exact: true }).click();
    await page.getByRole('combobox', { name: 'Who answers' }).fill('Code review');
    await lab.option(/^Code review/).click();
    await holdNewChat(page, 'pipeline');
    const editor = home(page).getByRole('textbox', { name: 'Message' });
    await editor.fill('Captured pipeline message');
    await home(page).getByRole('button', { name: 'Start chat' }).click();
    await expect.poll(() => page.evaluate(() => window.composerSendGate?.phase)).toBe('waiting');
    await editor.fill('The next pipeline draft');
    await editor.fill('Captured pipeline message');
    await releaseNewChat(page);
    await lab.nav('New chat').click();
    await expect(home(page).getByRole('textbox', { name: 'Message' })).toHaveValue('Captured pipeline message');
  });

  test('saving a template captures acknowledgement before async save and preserves retyped Home input', async ({ lab, page }) => {
    const composer = home(page);
    await composer.getByRole('button', { name: 'Pi', exact: true }).click();
    await page.getByRole('radio', { name: 'Pipelines' }).click();
    await lab.option(/^Review loop.*built-in/).click();
    await expect(composer.getByRole('group', { name: 'Pipeline for this message' })).toContainText('Runs Review loop');
    await holdNewChat(page, 'template');
    await composer.getByRole('textbox', { name: 'Message' }).fill('Captured template message');
    await composer.getByRole('button', { name: 'Start chat' }).click();
    await expect.poll(() => page.evaluate(() => window.composerSendGate?.phase)).toBe('waiting');
    // A new editor deliberately repeats the sent words while the old template
    // save is pending. Capturing only after save would erase this newer draft.
    await lab.openSettings();
    await lab.nav('New chat').click();
    const editor = home(page).getByRole('textbox', { name: 'Message' });
    await editor.fill('');
    await editor.fill('Captured template message');
    await releaseNewChat(page);
    await expect(page.getByRole('article', { name: 'Pipeline run: Review loop' })).toBeVisible();
    await lab.nav('New chat').click();
    await expect(home(page).getByRole('textbox', { name: 'Message' })).toHaveValue('Captured template message');
    await lab.openSettings();
    await lab.nav('New chat').click();
    await expect(home(page).getByRole('textbox', { name: 'Message' })).toHaveValue('Captured template message');
  });

  test('a refused start retains the unsent draft and attachments', async ({ lab, page }) => {
    await holdNewChat(page, 'direct');
    const editor = home(page).getByRole('textbox', { name: 'Message' });
    await editor.fill('Retry this draft');
    await deliverImage(page, 'paste', 'retry.png');
    await expect(home(page).getByText('retry.png')).toBeVisible();
    await home(page).getByRole('button', { name: 'Start chat' }).click();
    await expect.poll(() => page.evaluate(() => window.composerSendGate?.phase)).toBe('waiting');
    await releaseNewChat(page, true);
    await expect(lab.toast('Could not start the chat')).toBeVisible();
    await expect(editor).toHaveValue('Retry this draft');
    await expect(home(page).getByRole('list', { name: 'Attached images' }).getByText('retry.png')).toBeVisible();
    await expect(home(page).getByRole('button', { name: 'Start chat' })).toBeEnabled();
  });
});

test.describe('attachments', () => {
  test('the paperclip attaches a screenshot and confirms a file reference; remove discards the image', async ({ lab, page }) => {
    await lab.open();
    const composer = home(page);
    const message = composer.getByRole('textbox', { name: 'Message' });
    await message.fill('What is wrong on this screen?');
    await composer.getByRole('button', { name: 'Attach images or files' }).click();
    const dialog = page.getByRole('dialog', { name: 'Reference this file by its path?' });
    await expect(dialog).toBeVisible();
    await expect(dialog).toContainText('The agent reads referenced files with its own tools.');
    await expect(dialog.getByRole('list', { name: 'File references' })).toContainText('@docs/lab-spec.pdf');
    await dialog.getByRole('button', { name: 'Insert references' }).click();
    await expect(dialog).toBeHidden();
    await expect(message).toHaveValue('What is wrong on this screen? @docs/lab-spec.pdf ');
    const images = composer.getByRole('list', { name: 'Attached images' });
    await expect(images.getByRole('img', { name: 'Preview of lab-screenshot.png' })).toBeVisible();
    await images.getByRole('button', { name: 'Remove lab-screenshot.png' }).click();
    await expect(images).toHaveCount(0);

    // Clipboard sources can offer the image as an item even with an empty file list.
    await deliverImage(page, 'paste', 'pasted.png', true);
    await expect(composer.getByRole('list', { name: 'Attached images' }).getByText('pasted.png')).toBeVisible();
    await composer.getByRole('button', { name: 'Start chat' }).click();
    const transcript = page.getByRole('region', { name: 'Conversation messages' });
    await expect(transcript.getByText('What is wrong on this screen? @docs/lab-spec.pdf')).toBeVisible();
    await expect(transcript.getByRole('list', { name: 'Attached images' }).getByText('Image')).toBeVisible();
  });

  test('a harness without image input explains why the paperclip is unavailable', async ({ lab, page }) => {
    await lab.open();
    const composer = home(page);
    await composer.getByRole('button', { name: 'Pi', exact: true }).click();
    await lab.option(/^Prime Agent/).click();
    const attach = composer.getByRole('button', { name: 'Attach images or files' });
    await expect(attach).toHaveAttribute('aria-disabled', 'true');
    await expect(attach).toHaveAccessibleDescription('Prime Agent accepts text only in Nano Desktop.');
    // Still focusable, so the reason can be read; activating it opens nothing.
    await attach.focus();
    await page.keyboard.press('Enter');
    await expect(page.getByRole('dialog')).toHaveCount(0);
    // A dropped image is refused with the reason instead of being dropped silently.
    await deliverImage(page, 'drop', 'dropped.png');
    await expect(composer.getByRole('alert')).toContainText('dropped.png was not attached. Prime Agent accepts text only in Nano Desktop.');
    await expect(composer.getByRole('list', { name: 'Attached images' })).toHaveCount(0);
  });

  for (const kind of ['drop', 'paste'] as const) {
    test(`a file ${kind} on a restricted new-chat project offers trust review`, async ({ lab, page }) => {
      await lab.open();
      const composer = home(page);
      await composer.getByRole('button', { name: /^Project and permissions: piui/ }).click();
      await page.getByRole('radio', { name: /^legacy-repo/ }).check();
      await page.keyboard.press('Escape');
      await expect(composer.getByText('This folder is restricted. Trust it to let agents work on its files.')).toBeVisible();

      await deliverImage(page, kind, 'restricted.png');
      const dialog = page.getByRole('dialog', { name: 'Trust legacy-repo?' });
      await expect(dialog).toBeVisible();
      await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();
      await expect(composer.getByRole('list', { name: 'Attached images' })).toHaveCount(0);
    });
  }

  test('an image dropped on an open chat is queued with the message', async ({ lab, page }) => {
    await lab.open();
    const message = await openChat(lab, /Route host calls through one transport/);
    await deliverImage(page, 'drop', 'diagram.png');
    await expect(page.getByRole('list', { name: 'Attached images' }).getByText('diagram.png')).toBeVisible();
    await message.fill('Does this diagram match the transport?');
    await page.keyboard.press('Enter');
    const transcript = page.getByRole('region', { name: 'Conversation messages' });
    await expect(transcript.getByText('Does this diagram match the transport?')).toBeVisible({ timeout: 15_000 });
    await expect(transcript.getByRole('list', { name: 'Attached images' }).last()).toContainText('Image');
    await expect(page.getByRole('list', { name: 'Attached images' }).getByText('diagram.png')).toHaveCount(0);
  });

  test('picker, paste and drop stage a follow-up while the current turn is working', async ({ lab, page }) => {
    await lab.open();
    const message = await openChat(lab, /Route host calls through one transport/);
    await message.fill('Install the tools, then walk through the event bus batching');
    await page.getByRole('button', { name: 'Send', exact: true }).click();
    await expect(page.getByRole('article', { name: 'Run a command', exact: true })).toBeVisible();

    await message.fill('Check these three images');
    await page.getByRole('button', { name: 'Attach images or files' }).click();
    const dialog = page.getByRole('dialog', { name: 'Reference this file by its path?' });
    await dialog.getByRole('button', { name: 'Insert references' }).click();
    await expect(message).toHaveValue('Check these three images @docs/lab-spec.pdf ');
    const images = page.getByRole('list', { name: 'Attached images' });
    await expect(images.getByText('lab-screenshot.png')).toBeVisible();
    await deliverImage(page, 'paste', 'clipboard.png', true);
    await expect(images.getByText('clipboard.png')).toBeVisible();
    await deliverImage(page, 'drop', 'dropped.png');
    await expect(images.getByText('dropped.png')).toBeVisible();

    await page.getByRole('button', { name: 'Add to queue', exact: true }).click();
    const queue = page.getByRole('region', { name: 'Message queue' });
    const followUp = queue.getByRole('article').filter({ hasText: 'Check these three images @docs/lab-spec.pdf' });
    await expect(followUp.getByLabel('Attached images')).toHaveText('lab-screenshot.png, clipboard.png, dropped.png');
    await expect(page.getByRole('region', { name: 'Conversation messages' }).getByText('Check these three images')).toHaveCount(0);
  });

  test('a pasted image alone can be sent from an open chat', async ({ lab, page }) => {
    await lab.open();
    const message = await openChat(lab, /Route host calls through one transport/);
    const send = page.getByRole('button', { name: 'Send', exact: true });
    await expect(message).toHaveValue('');
    await expect(send).toBeDisabled();
    await deliverImage(page, 'paste', 'alone.png');
    await expect(page.getByRole('list', { name: 'Attached images' }).getByText('alone.png')).toBeVisible();
    // The send button wakes up and the field shows the line that goes with the image.
    await expect(send).toBeEnabled();
    await expect(message).toHaveAttribute('placeholder', 'See the attached image.');
    await send.click();
    const transcript = page.getByRole('region', { name: 'Conversation messages' });
    await expect(transcript.getByText('See the attached image.')).toBeVisible({ timeout: 15_000 });
    await expect(transcript.getByRole('list', { name: 'Attached images' }).last()).toContainText('Image');
    await expect(page.getByRole('list', { name: 'Attached images' }).getByText('alone.png')).toHaveCount(0);
  });

  test('a pasted image alone starts a new chat', async ({ lab, page }) => {
    await lab.open();
    const composer = home(page);
    const start = composer.getByRole('button', { name: 'Start chat' });
    await expect(start).toBeDisabled();
    // A paste before the first catalog selection has no project to attach to.
    await expect(composer.getByRole('button', { name: 'Project and permissions: piui', exact: true })).toBeVisible();
    await expect(composer.getByRole('button', { name: 'Pi', exact: true })).toBeEnabled();
    await deliverImage(page, 'paste', 'first.png');
    await expect(composer.getByText('first.png')).toBeVisible();
    await expect(start).toBeEnabled();
    await start.click();
    const transcript = page.getByRole('region', { name: 'Conversation messages' });
    await expect(transcript.getByText('See the attached image.')).toBeVisible({ timeout: 15_000 });
  });
});

test.describe('mentions', () => {
  test('@ picks a project file with the keyboard', async ({ lab, page }) => {
    await lab.open();
    const composer = home(page);
    const message = composer.getByRole('textbox', { name: 'Message' });
    await message.fill('Explain @chat/comp');
    const files = page.getByRole('listbox', { name: 'Project files' });
    await expect(files.getByRole('option').first()).toHaveText('src/app/chat/ChatComposer.svelte');
    await expect(message).toHaveAttribute('aria-activedescendant', 'new-chat-menu-0');
    await page.keyboard.press('Enter');
    await expect(message).toHaveValue('Explain @src/app/chat/ChatComposer.svelte ');
    await expect(files).toBeHidden();
    // Escape closes the menu without changing the text.
    await message.pressSequentially('@READ');
    await expect(page.getByRole('listbox', { name: 'Project files' })).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.getByRole('listbox', { name: 'Project files' })).toBeHidden();
    await expect(message).toHaveValue('Explain @src/app/chat/ChatComposer.svelte @READ');
  });

  test('/ lists the harness commands with a badge and inserts, never runs, them', async ({ lab, page }) => {
    await lab.open();
    const message = await openChat(lab, /Map pipeline editor shortcuts/);
    await message.fill('/rev');
    const commands = page.getByRole('listbox', { name: 'Available commands' });
    const review = commands.getByRole('option', { name: /\/review/ });
    await expect(review).toContainText('Claude');
    await expect(review).toContainText('Review the current changes');
    await review.click();
    await expect(message).toHaveValue('/review ');
    await expect(commands).toBeHidden();
    // PiUI's own commands keep their badge beside the native ones.
    await message.fill('/');
    await expect(page.getByRole('listbox', { name: 'Available commands' }).getByRole('option', { name: /\/run/ })).toContainText('Nano');
  });

  test('$ inserts a Codex skill mention', async ({ lab, page }) => {
    await lab.open();
    const message = await openChat(lab, /Route host calls through one transport/);
    await message.fill('Please use $te');
    const skills = page.getByRole('listbox', { name: 'Skills' });
    await expect(skills.getByRole('option', { name: /\$test-runner/ })).toBeVisible();
    await page.keyboard.press('Tab');
    await expect(message).toHaveValue('Please use $test-runner ');
  });

  test('$ offers Codex skills in a new chat, and nothing for a harness without them', async ({ lab, page }) => {
    await lab.open();
    const composer = home(page);
    const message = composer.getByRole('textbox', { name: 'Message' });
    await message.fill('Costs $5');
    await expect(page.getByRole('listbox', { name: 'Skills' })).toHaveCount(0);
    await composer.getByRole('button', { name: 'Pi', exact: true }).click();
    await lab.option(/^Codex/).click();
    await message.fill('Run $te');
    await expect(page.getByRole('listbox', { name: 'Skills' }).getByRole('option', { name: /\$test-runner/ })).toBeVisible();
    await page.keyboard.press('Enter');
    await expect(message).toHaveValue('Run $test-runner ');
  });
});

test.describe('new chat home', () => {
  test('Home is the title and the composer: no shortcut cards, no chat list, the composer is the first tab stop', async ({ lab, page }) => {
    await lab.open();
    const composer = home(page);
    await expect(composer.getByRole('heading', { level: 1, name: 'What should we work on?' })).toBeVisible();
    const message = composer.getByRole('textbox', { name: 'Message' });
    await expect(message).toBeVisible();
    await expect(lab.main.getByRole('button', { name: 'Build a pipeline' })).toHaveCount(0);
    await expect(lab.main.getByRole('button', { name: 'Review runs' })).toHaveCount(0);
    await expect(lab.main.getByRole('heading', { name: 'Recent chats' })).toHaveCount(0);
    // Nothing on Home precedes the composer: from the main landmark, Tab reaches its
    // Chat | Fusion switch (ADR-043, one tab stop) and then the message box.
    await expect(page.getByLabel('Chat type')).toBeVisible();
    await lab.main.focus();
    await page.keyboard.press('Tab');
    await expect(page.getByLabel('Chat type').locator(':focus')).toHaveCount(1);
    await page.keyboard.press('Tab');
    await expect(message).toBeFocused();
  });

  test('safe mode adds no hint to Home: the banner already says it', async ({ lab, page }) => {
    await lab.open('safe');
    await expect(home(page).getByRole('textbox', { name: 'Message' })).toBeDisabled();
    await expect(page.getByText('Safe mode is on: history is readable, agents are not started.')).toHaveCount(0);
  });

  test('the project chip names a permission only after it left the harness default', async ({ lab, page }) => {
    await lab.open();
    const composer = home(page);
    const chip = composer.getByRole('button', { name: /^Project and permissions/ });
    await expect(chip).toHaveAccessibleName(/^Project and permissions: piui$/);
    await chip.click();
    await expect(page.getByRole('radio', { name: /^Harness default/ })).toBeChecked();
    await page.getByRole('radio', { name: /^Read only/ }).check();
    await page.keyboard.press('Escape');
    await expect(chip).toHaveAccessibleName(/^Project and permissions: piui · Read only$/);
    await chip.click();
    await page.getByRole('radio', { name: /^Harness default/ }).check();
    await page.keyboard.press('Escape');
    await expect(chip).toHaveAccessibleName(/^Project and permissions: piui$/);
  });

  test('a restricted project shows no model spinner, even when it was picked while models were loading', async ({ lab, page }) => {
    // A slow catalog keeps the Codex probe in flight while the project changes.
    await lab.open('demo', '&catalog=slow');
    const composer = home(page);
    await composer.getByRole('button', { name: 'Pi', exact: true }).click();
    await lab.option(/^Codex/).click();
    await expect(composer.getByRole('button', { name: 'Default model' })).toHaveAttribute('aria-busy', 'true');
    await composer.getByRole('button', { name: /^Project and permissions: piui/ }).click();
    await page.getByRole('radio', { name: /^legacy-repo/ }).check();
    await page.keyboard.press('Escape');
    await expect(page.getByText('This folder is restricted. Trust it to let agents work on its files.')).toBeVisible();
    await expect(composer.getByRole('button', { name: 'Default model' })).not.toHaveAttribute('aria-busy', 'true');
  });

  test('a failed resource discovery keeps the models and offers a retry', async ({ lab, page }) => {
    await lab.open('demo', '&catalog=no-resources');
    const composer = home(page);
    await composer.getByRole('button', { name: 'Pi', exact: true }).click();
    await lab.option(/^Codex/).click();
    const warning = page.getByRole('status').filter({ hasText: 'Skills, MCP servers and tools could not be loaded from the harness.' });
    await expect(warning).toBeVisible();
    await warning.getByRole('button', { name: 'Retry' }).click();
    await expect(warning).toBeVisible();
    await composer.getByRole('button', { name: 'Default model' }).click();
    await expect(lab.option(/^GPT Lab 5 Codex/)).toBeVisible();
  });

  test('a coded catalog refusal settles at once instead of after the retry', async ({ lab, page }) => {
    await lab.open('empty');
    const composer = home(page);
    await composer.getByRole('button', { name: 'Pi', exact: true }).click();
    await lab.option(/^Claude Code/).click();
    const models = composer.getByRole('button', { name: 'Default model' });
    // The lab answers a probe after ~350 ms; a retry would add 1.5 s and a second probe.
    await expect(models).not.toHaveAttribute('aria-busy', 'true', { timeout: 1_200 });
    await models.click();
    await page.getByPlaceholder('Search models').fill('zzz');
    await expect(page.getByText('Could not load models', { exact: true })).toBeVisible();
  });
});

test('a harness catalog refresh never undoes the new-chat harness and model pick', async ({ lab, page }) => {
  await lab.open();
  const composer = home(page);
  await composer.getByRole('button', { name: 'Pi', exact: true }).click();
  await lab.option(/^Codex/).click();
  await composer.getByRole('button', { name: 'Default model' }).click();
  await lab.option(/^GPT Lab 5 Codex/).click();
  await expect(composer.getByRole('button', { name: 'GPT Lab 5 Codex', exact: true })).toBeVisible();
  // Pinning a project reloads the workspace catalog (like any session event).
  await lab.sidebar.getByRole('button', { name: 'Options for piui' }).click();
  await page.getByRole('menuitem', { name: 'Unpin' }).click();
  await lab.sidebar.getByRole('button', { name: 'Options for piui' }).click();
  await expect(page.getByRole('menuitem', { name: 'Pin to top' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(composer.getByRole('button', { name: 'Codex', exact: true })).toBeVisible();
  await expect(composer.getByRole('button', { name: 'GPT Lab 5 Codex', exact: true })).toBeVisible();
});
