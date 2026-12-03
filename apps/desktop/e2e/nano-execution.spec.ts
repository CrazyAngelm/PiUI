import type { Locator } from '@playwright/test';
import { expect, test } from './fixtures';
import type { NanoMoveWorkRequestV1 } from '../../../contracts/nano-execution-ui-v1';

test('use the keyboard to opt in, pair and move a Nano chat with approved files', async ({ lab, page }) => {
  await lab.open('demo', '&execution=on');
  await lab.sidebar.getByRole('button', { name: /Sign in to Nano/ }).click();
  const signIn = page.getByRole('button', { name: 'Sign in for connected work' });
  await signIn.focus();
  await page.keyboard.press('Enter');
  await expect(lab.main.getByText('Synthetic Person', { exact: true })).toBeVisible();
  await lab.chat('Route host calls through one transport').click();

  const options = lab.sidebar.getByRole('button', { name: 'Options for Route host calls through one transport', exact: true });
  await options.focus();
  await page.keyboard.press('Enter');
  const moveAction = page.getByRole('menuitem', { name: 'Move work to another device…' });
  await moveAction.focus();
  await page.keyboard.press('Enter');
  const dialog = page.getByRole('dialog', { name: 'Move work' });
  await expect(dialog.getByRole('radio', { name: /Travel laptop/ })).toBeDisabled();
  await dialog.getByRole('radio', { name: /Linux server/ }).focus();
  await page.keyboard.press('Space');
  await dialog.getByRole('button', { name: 'Pair device' }).focus();
  await page.keyboard.press('Enter');
  await expect(dialog.getByText('1234 5678 9012')).toBeVisible();
  await dialog.getByRole('button', { name: 'Confirm device' }).focus();
  await page.keyboard.press('Enter');

  await expect(dialog.getByText('transport-notes.md')).toBeVisible();
  const move = dialog.getByRole('button', { name: 'Move', exact: true });
  await expect(move).toBeDisabled();
  await dialog.getByRole('checkbox', { name: 'Send the available chat files' }).focus();
  await page.keyboard.press('Space');
  await move.focus();
  await page.keyboard.press('Enter');
  const paused = 'Paused here. Destination confirmation is still pending.';
  const active = 'Active on the destination. You can close this device.';
  await expect(dialog.getByRole('status')).toHaveText(paused);
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await expect(lab.main.getByText(paused, { exact: true })).toBeVisible();
  await expect(lab.main.getByRole('textbox', { name: 'Message' })).toHaveCount(0);
  await expect(lab.main.getByRole('button', { name: 'Resume', exact: true })).toHaveCount(0);
  await options.focus();
  await page.keyboard.press('Enter');
  await moveAction.focus();
  await page.keyboard.press('Enter');
  await expect(dialog.getByRole('status')).toHaveText(paused);
  await expect(dialog.getByText('Destination Linux server', { exact: true })).toBeVisible();
  await dialog.getByRole('button', { name: 'Check destination' }).focus();
  await page.keyboard.press('Enter');
  await expect(dialog.getByRole('status')).toHaveText(active);
  const calls = await page.evaluate(() => (window as Window & { __piuiLabNanoMoves?: NanoMoveWorkRequestV1[] }).__piuiLabNanoMoves ?? []);
  expect(calls).toHaveLength(2);
  expect(calls[1]).toEqual({ ...calls[0], attachmentIds: [] });
  expect(calls[0]?.attachmentIds).toHaveLength(4);
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await expect(lab.main.getByText(active, { exact: true })).toBeVisible();
});

test('receive work by keyboard and explicitly trust the exact received folder', async ({ lab, page }) => {
  await lab.open('demo', '&nano=signed-in&execution=on');
  const settings = await lab.openSettings();
  await settings.getByRole('button', { name: 'Nano account' }).click();
  const receive = page.getByRole('button', { name: 'Receive work…' });
  await receive.focus();
  await page.keyboard.press('Enter');
  const dialog = page.getByRole('dialog', { name: 'Receive work' });
  await dialog.getByRole('textbox', { name: 'Code shown on the sending device' }).fill('1234 5678 9012');
  await page.keyboard.press('Enter');
  await expect(dialog.getByText('Codes match. Confirm on the sending device.')).toBeVisible();
  await dialog.getByRole('button', { name: 'Accept work' }).focus();
  await page.keyboard.press('Enter');
  await expect(dialog.getByText('D:/lab/received/nano-work', { exact: true })).toBeVisible();
  await expect(dialog.getByText('Trust is not a sandbox.')).toBeVisible();
  await dialog.getByRole('button', { name: 'Trust folder' }).focus();
  await page.keyboard.press('Enter');
  await expect(dialog).toBeHidden();
  await expect(page.getByRole('heading', { name: 'Received Nano work' })).toBeVisible();
});

test('hand off a Codex conversation and wait for destination activation', async ({ lab, page }) => {
  await lab.open('demo', '&nano=signed-in&execution=on');
  const title = 'Investigate crash on startup';
  await lab.chat(title).click();
  await lab.sidebar.getByRole('button', { name: `Options for ${title}` }).focus();
  await page.keyboard.press('Enter');
  await page.getByRole('menuitem', { name: 'Move work to another device…' }).focus();
  await page.keyboard.press('Enter');
  const dialog = page.getByRole('dialog', { name: 'Move work' });
  const destination = dialog.getByRole('radio', { name: /Desktop PC/ });
  await destination.focus();
  await page.keyboard.press('Space');
  await expect(dialog.getByText(/Close this conversation in any other client/)).toBeVisible();
  await expect(dialog.getByRole('button', { name: 'Continue in Nano Web' })).toHaveCount(0);
  const move = dialog.getByRole('button', { name: 'Move', exact: true });
  await move.press('Enter');
  await expect(dialog.getByRole('status')).toHaveText('Paused here. Destination confirmation is still pending.');
  await dialog.getByRole('button', { name: 'Check destination' }).press('Enter');
  await expect(dialog.getByRole('status')).toHaveText('Active on the destination. You can close this device.');
  const calls = await page.evaluate(() => window.__piuiLabNanoMoves ?? []);
  expect(calls).toHaveLength(2);
  expect(calls[1]).toEqual({ ...calls[0], attachmentIds: [] });
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await expect(lab.main.getByText('Active on the destination. You can close this device.')).toBeVisible();
  await expect(lab.main.getByRole('textbox', { name: 'Message' })).toHaveCount(0);
  await expect(lab.main.getByRole('button', { name: 'Resume' })).toHaveCount(0);
});

test('hide connected work when the server capability is unavailable', async ({ lab, page }) => {
  await lab.open('demo', '&execution=disabled');
  const settings = await lab.openSettings();
  await settings.getByRole('button', { name: 'Nano account' }).click();
  await page.getByRole('button', { name: 'Sign in for connected work' }).click();
  await expect(lab.main.getByRole('alert')).toHaveText('Connected work is unavailable on this Nano server.');
  await lab.main.getByRole('button', { name: 'Sign in', exact: true }).click();
  await expect(lab.main.getByText('Synthetic Person', { exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Receive work…' })).toHaveCount(0);
  await lab.sidebar.getByRole('button', { name: 'Options for Route host calls through one transport', exact: true }).click();
  await expect(page.getByRole('menuitem', { name: 'Move work to another device…' })).toHaveCount(0);
});

test('open a Nano Web offer and send a chat with a selected attachment by keyboard', async ({ lab, page }) => {
  await lab.open('demo', '&nano=signed-in&execution=on&web-context=ready');
  const press = async (locator: Locator, key = 'Enter') => {
    await locator.focus();
    await page.keyboard.press(key);
  };

  const rail = page.getByRole('navigation', { name: 'Main navigation' });
  await press(rail.getByRole('button', { name: 'New chat', exact: true }));
  await press(page.getByRole('button', { name: 'From Nano Web…' }));
  const offers = page.getByRole('group', { name: 'Continue with context', exact: true });
  await press(offers.getByRole('button', { name: /Continue with context: Web dialog from/ }).first());
  await expect(page.getByRole('status').filter({ hasText: /Continue with context: .*messages, .*files/ })).toBeVisible();

  await lab.open('demo', '&execution=on');
  await press(lab.sidebar.getByRole('button', { name: /Sign in to Nano/ }));
  await press(page.getByRole('button', { name: 'Sign in for connected work' }));
  await expect(page.getByText('Synthetic Person', { exact: true }).first()).toBeVisible();
  const title = 'Route host calls through one transport';
  await press(lab.chat(title));
  await press(lab.sidebar.getByRole('button', { name: `Options for ${title}`, exact: true }));
  await press(page.getByRole('menuitem', { name: 'Move work to another device…' }));
  const move = page.getByRole('dialog', { name: 'Move work', exact: true });
  await press(move.getByRole('button', { name: 'Continue in Nano Web', exact: true }));

  const send = page.getByRole('dialog', { name: 'Continue in Nano Web', exact: true });
  await press(send.getByRole('radio').first(), 'Space');
  const submit = send.getByRole('button', { name: 'Send to Nano Web', exact: true });
  await expect(submit).toBeDisabled();
  await press(send.getByRole('checkbox', { name: /transport-notes\.md/ }), 'Space');
  await press(send.getByRole('checkbox', { name: /I agree to send this chat/ }), 'Space');
  await expect(submit).toBeEnabled();
  await press(submit);
  await expect(send.getByRole('status').filter({ hasText: /Sent to .*: .* messages, 1 files/ })).toBeVisible();
});
