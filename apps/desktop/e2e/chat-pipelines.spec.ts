import type { Locator, Page } from '@playwright/test';
import { labUuid } from '../src/host-api/lab/labRandom';
import { expect, test, type Lab } from './fixtures';

// Same seed as demoChats, without loading the browser-only Lab runtime in Node.
const demoProjectId = labUuid('demo:project:piui');

/** The composer on Home ("What should we work on?"). */
function home(page: Page): Locator {
  return page.getByRole('region', { name: 'What should we work on?' });
}

test.describe('chat pipelines', () => {
  test('the agent chooses and starts a saved pipeline from an ordinary chat', async ({ lab, page }) => {
    await lab.open();
    await home(page).getByRole('textbox', { name: 'Message' }).fill('Hello');
    await home(page).getByRole('button', { name: 'Start chat' }).click();
    await page.getByTitle('Who answers', { exact: true }).click();
    await page.getByRole('radio', { name: 'Pipelines' }).click();
    await lab.option(/^Agent chooses a pipeline/).click();
    await expect(page.getByRole('button', { name: 'Agent chooses a pipeline' })).toBeVisible();
    await page.getByRole('textbox', { name: 'Message' }).fill('Review the proposed checkout change');
    await page.getByRole('button', { name: 'Send', exact: true }).click();

    const run = page.getByRole('article', { name: 'Pipeline run: Code review' });
    await expect(run).toBeVisible();
    await expect(run).toHaveCount(1);
    await expect(page.getByRole('button', { name: 'Agent chooses a pipeline' })).toHaveCount(0);
  });

  test('a pipeline choice only applies to the chat that opted in', async ({ lab, page }) => {
    await lab.open();
    await home(page).getByRole('textbox', { name: 'Message' }).fill('Hello');
    await home(page).getByRole('button', { name: 'Start chat' }).click();
    await page.getByTitle('Who answers', { exact: true }).click();
    await page.getByRole('radio', { name: 'Pipelines' }).click();
    await lab.option(/^Agent chooses a pipeline/).click();
    await expect(page.getByRole('button', { name: 'Agent chooses a pipeline' })).toBeVisible();

    await lab.chat(/Route host calls through one transport/).click();
    await expect(page.getByRole('button', { name: 'Agent chooses a pipeline' })).toHaveCount(0);
    await page.getByRole('textbox', { name: 'Message' }).fill('Review this other chat directly');
    await page.getByRole('button', { name: 'Send', exact: true }).click();
    const messages = page.getByRole('region', { name: 'Conversation messages' });
    await expect(messages).toContainText('Review this other chat directly');
    await expect(messages).not.toContainText('pipeline selection request');
    await expect(page.getByRole('article', { name: 'Pipeline run: Code review' })).toHaveCount(0);
  });

  test('the Direct picker lists available agents by name only', async ({ lab, page }) => {
    await lab.open('empty');
    const composer = home(page);
    await composer.getByRole('button', { name: 'Pi', exact: true }).press('Enter');
    const search = page.getByRole('combobox', { name: 'Who answers' });
    await expect(search).toBeFocused();
    await expect(lab.option(/^Codex/)).toHaveText('Codex');
    await expect(lab.option(/^Hermes/)).toHaveCount(0);
    await expect(lab.option(/^Prime Agent/)).toHaveCount(0);
    await search.fill('Hermes');
    await expect(page.getByText('Nothing found', { exact: true })).toBeVisible();
    await search.fill('Codex');
    await search.press('ArrowDown');
    await search.press('Enter');
    await expect(composer.getByRole('button', { name: 'Codex', exact: true })).toBeVisible();
  });

  test('a new chat goes through a pipeline, then the chat agent gets its result', async ({ lab, page }) => {
    test.slow(); // The lab run and the follow-up turn use real timers.
    await lab.open();
    const composer = home(page);
    await composer.getByRole('button', { name: 'Pi', exact: true }).click();
    await page.getByRole('combobox', { name: 'Who answers' }).fill('Code review');
    await lab.option(/^Code review/).click();
    // A pipeline picks the models of its steps; only who answers stays.
    await expect(composer.getByRole('button', { name: 'Default model' })).toHaveCount(0);
    await expect(composer.getByRole('group', { name: 'Pipeline for this message' })).toContainText('then Prime Agent continues the chat');

    await composer.getByRole('textbox', { name: 'Message' }).fill('Review the login flow for session fixation');
    await composer.getByRole('button', { name: 'Start chat' }).click();

    const card = page.getByRole('article', { name: 'Pipeline run: Code review' });
    await expect(card).toBeVisible();
    await expect(card).toContainText('Succeeded', { timeout: 30_000 });
    await expect(card).toContainText('Answer from Reviewer');

    // Follow-ups talk to the chat's own agent and carry the result once.
    await expect(page.getByText('The next message hands the pipeline result to Prime Agent.')).toBeVisible();
    await page.getByRole('textbox', { name: 'Message' }).fill('Summarize the risks in two bullets');
    await page.getByRole('button', { name: 'Send', exact: true }).click();
    const transcript = page.getByRole('region', { name: 'Conversation messages' });
    await expect(transcript.getByText('Handed on the result of Code review')).toBeVisible();
    await expect(page.getByText('The next message hands the pipeline result to Prime Agent.')).toHaveCount(0);
  });

  test('a saved pipeline shows its result and approval inside the originating chat', async ({ lab, page }) => {
    test.slow();
    await lab.open();
    // Home has already read the project's saved pipelines before this one is created.
    const starters = home(page).getByRole('group', { name: 'Start with a pipeline' });
    await expect(starters.getByRole('button', { name: 'Code review', exact: true })).toBeVisible();
    const editor = await lab.openPipelines();
    await editor.getByRole('button', { name: /^Review loop/ }).click();
    await editor.getByRole('group', { name: 'Developer', exact: true }).click();
    const inspector = page.getByRole('complementary', { name: 'Node settings' });
    await inspector.getByRole('tab', { name: 'Flow' }).click();
    await inspector.getByRole('switch', { name: 'A person approves the result' }).click();
    await inspector.getByRole('button', { name: 'Close' }).click();
    await editor.getByRole('button', { name: 'Save', exact: true }).click();
    await expect(lab.toast('Pipeline saved')).toBeVisible();

    await lab.chat(/Route host calls through one transport/).click();
    const message = page.getByRole('textbox', { name: 'Message', exact: true });
    await expect(message).toBeVisible();
    await page.getByTitle('Who answers').click();
    await page.getByRole('radio', { name: 'Pipelines' }).click();
    await page.getByRole('combobox', { name: 'Who answers' }).fill('Review loop');
    const saved = lab.option(/^Review loop/);
    await expect(saved).toBeVisible();
    await saved.click();
    await message.fill('Cover the cancellation path of the transport with a test.');
    await message.press('Enter');

    const card = page.getByRole('article', { name: 'Pipeline run: Review loop' });
    const approval = card.getByRole('region', { name: 'Needs approval' });
    await expect(approval.getByRole('heading', { name: 'Implementation' })).toBeVisible({ timeout: 30_000 });
    await expect(approval).toContainText('Route listen through the transport');
    await approval.getByRole('button', { name: 'Approve result' }).click();
    await expect(approval).toHaveCount(0);
    await expect(card).toContainText('Reviewer');
  });

  test('a template chosen in the composer is saved and run on send, without opening the editor', async ({ lab, page }) => {
    test.slow(); // The lab run uses real timers.
    await lab.open();
    const composer = home(page);
    await composer.getByRole('button', { name: 'Pi', exact: true }).click();
    await page.getByRole('radio', { name: 'Pipelines' }).click();
    await lab.option(/^Review loop.*built-in/).click();

    // Choosing only selects: the editor stays closed and the chip names the template.
    await expect(page.getByRole('region', { name: 'Pipeline editor' })).toHaveCount(0);
    await expect(composer.getByRole('button', { name: 'Review loop', exact: true })).toBeVisible();
    await expect(composer.getByRole('group', { name: 'Pipeline for this message' })).toContainText('Runs Review loop');

    await composer.getByRole('textbox', { name: 'Message' }).fill('Add input validation to the signup form');
    await composer.getByRole('button', { name: 'Start chat' }).click();

    await expect(lab.toast(/Saved .Review loop. to this project.s pipelines/)).toBeVisible();
    await expect(page.getByRole('region', { name: 'Pipeline editor' })).toHaveCount(0);
    await expect(page.getByRole('article', { name: 'Pipeline run: Review loop' })).toBeVisible({ timeout: 30_000 });
  });

  test('the executor picker has a Direct and a Pipelines tab, and only Pipelines offers the editor', async ({ lab, page }) => {
    await lab.open();
    const composer = home(page);
    await composer.getByRole('button', { name: 'Pi', exact: true }).click();
    const search = page.getByRole('combobox', { name: 'Who answers' });
    const manage = page.getByRole('button', { name: 'Manage pipelines' });
    const tabs = page.getByRole('group', { name: 'Executor type' });

    // Opens on the tab of the current executor, with the search focused.
    await expect(search).toBeFocused();
    await expect(tabs.getByRole('radio', { name: 'Direct' })).toBeChecked();
    await expect(manage).toHaveCount(0);
    await expect(lab.option(/^Review loop/)).toHaveCount(0);

    // Left and right switch the tab while the search is empty; clicking a tab keeps the search focused.
    await page.keyboard.press('ArrowRight');
    await expect(tabs.getByRole('radio', { name: 'Pipelines' })).toBeChecked();
    await expect(lab.option(/^Review loop.*built-in/)).toBeVisible();
    await expect(manage).toBeVisible();
    await tabs.getByRole('radio', { name: 'Direct' }).click();
    await expect(search).toBeFocused();
    await expect(manage).toHaveCount(0);

    // A search spans both tabs.
    await search.fill('Review loop');
    await expect(lab.option(/^Review loop.*built-in/)).toBeVisible();
    await search.fill('');

    await tabs.getByRole('radio', { name: 'Pipelines' }).click();
    await manage.click();
    await expect(page.getByRole('region', { name: 'Pipeline editor' })).toBeVisible({ timeout: 30_000 });
  });

  test('project, permissions and worktree share one keyboard-operable chip', async ({ lab, page }) => {
    await lab.open();
    const composer = home(page);
    const chip = composer.getByRole('button', { name: /^Project and permissions: piui/ });
    await chip.focus();
    await page.keyboard.press('Enter');
    const readOnly = page.getByRole('radio', { name: /^Read only/ });
    await readOnly.check();
    await page.keyboard.press('Escape');
    await expect(composer.getByRole('button', { name: /^Project and permissions: piui · Read only$/ })).toBeVisible();
  });
});

test.describe('the executor of a new chat', () => {
  const CHOICE_KEY = 'piui.shell.newchat.v1';

  test('starts as the last one chosen: a pipeline or a harness, also after a restart', async ({ lab, page }) => {
    await lab.open();
    const composer = home(page);
    const pipeline = composer.getByRole('group', { name: 'Pipeline for this message' });
    await expect(composer.getByRole('button', { name: 'Pi', exact: true })).toBeVisible();
    await expect(pipeline).toHaveCount(0);

    await composer.getByRole('button', { name: 'Pi', exact: true }).click();
    await page.getByRole('combobox', { name: 'Who answers' }).fill('Code review');
    await lab.option(/^Code review/).click();
    await expect(pipeline).toContainText('then Prime Agent continues the chat');

    // Another screen and back: a new composer starts with the pipeline.
    await lab.openRuns();
    await lab.nav('New chat').click();
    await expect(composer.getByRole('button', { name: 'Code review', exact: true })).toBeVisible();
    await expect(pipeline).toContainText('then Prime Agent continues the chat');

    // A restart: the lab host starts over, the stored picks stay.
    await page.reload();
    await expect(lab.sidebar).toBeVisible({ timeout: 30_000 });
    await expect(composer.getByRole('button', { name: 'Code review', exact: true })).toBeVisible();
    await expect(pipeline).toContainText('then Prime Agent continues the chat');

    // A harness chosen instead is what the next chat starts with.
    await composer.getByRole('button', { name: 'Code review', exact: true }).click();
    await page.getByRole('combobox', { name: 'Who answers' }).fill('Codex');
    await lab.option(/^Codex/).click();
    await expect(composer.getByRole('button', { name: 'Codex', exact: true })).toBeVisible();
    await expect(pipeline).toHaveCount(0);
    await page.reload();
    await expect(lab.sidebar).toBeVisible({ timeout: 30_000 });
    await expect(composer.getByRole('button', { name: 'Codex', exact: true })).toBeVisible();
    await expect(pipeline).toHaveCount(0);
  });

  test('a remembered pipeline that is gone falls back to the harness without an error', async ({ lab, page }) => {
    await page.addInitScript(({ workspace, key }) => {
      localStorage.setItem(key, JSON.stringify({
        [workspace]: { harness: 'codex', executor: { pipeline: 'deleted-pipeline', chatDefault: '' } },
      }));
    }, { workspace: demoProjectId, key: CHOICE_KEY });
    await lab.open();
    const composer = home(page);
    await expect(composer.getByRole('button', { name: 'Codex', exact: true })).toBeVisible();
    // The check of the remembered pipeline is asynchronous: give it the time it needs to have failed.
    await page.waitForTimeout(500);
    await expect(composer.getByRole('group', { name: 'Pipeline for this message' })).toHaveCount(0);
    await expect(composer.getByRole('button', { name: 'Codex', exact: true })).toBeVisible();
    await expect(page.getByText(/no longer saved/)).toHaveCount(0);
    await expect(composer.getByRole('textbox', { name: 'Message' })).toBeEnabled();
  });

  test('safe mode keeps talking to the harness even when a pipeline was remembered', async ({ lab, page }) => {
    await lab.open();
    const composer = home(page);
    await composer.getByRole('button', { name: 'Pi', exact: true }).click();
    await page.getByRole('combobox', { name: 'Who answers' }).fill('Code review');
    await lab.option(/^Code review/).click();
    await expect(composer.getByRole('group', { name: 'Pipeline for this message' })).toBeVisible();

    await lab.open('safe');
    await expect(composer.getByRole('textbox', { name: 'Message' })).toBeDisabled();
    await page.waitForTimeout(500);
    await expect(composer.getByRole('group', { name: 'Pipeline for this message' })).toHaveCount(0);
    await expect(composer.getByRole('button', { name: 'Code review', exact: true })).toHaveCount(0);
  });

  /**
   * Restarts the lab with the launch command read held back, as a slow host would answer. The first
   * page load has no hold: the pipeline is chosen there, so a restart finds it remembered.
   */
  async function restartWithSlowPipelineRead(page: Page): Promise<{ release: () => void; reads: () => number }> {
    let reads = 0;
    let release!: () => void;
    const gate = new Promise<void>((resolve) => { release = resolve; });
    await page.exposeFunction('holdLaunchCommand', async () => {
      reads += 1;
      await gate;
    });
    await page.route('**/src/host-api/lab/labHost.ts*', async (route) => {
      const response = await route.fetch();
      const body = (await response.text()).replace(
        'const handler = handlers[command];',
        'if (command === "orchestration_get_launch_command_v6") await window.holdLaunchCommand();\nconst handler = handlers[command];',
      );
      await route.fulfill({ response, body });
    });
    await page.reload();
    return { release, reads: () => reads };
  }

  async function chooseReviewPipeline(lab: Lab, page: Page): Promise<void> {
    const composer = home(page);
    await composer.getByRole('button', { name: 'Pi', exact: true }).click();
    await page.getByRole('combobox', { name: 'Who answers' }).fill('Code review');
    await lab.option(/^Code review/).click();
    await expect(composer.getByRole('group', { name: 'Pipeline for this message' })).toBeVisible();
  }

  test('a send waits for the remembered pipeline to be checked, then goes through it', async ({ lab, page }) => {
    await lab.open();
    await chooseReviewPipeline(lab, page);
    const { release, reads } = await restartWithSlowPipelineRead(page);
    const composer = home(page);
    const message = composer.getByRole('textbox', { name: 'Message' });
    const start = composer.getByRole('button', { name: 'Start chat' });
    try {
      await expect(lab.sidebar).toBeVisible({ timeout: 30_000 });
      await expect.poll(reads).toBeGreaterThan(0);
      await message.fill('Review the login flow');
      // The check is still open: neither the button nor Enter starts a direct chat that would replace the memory.
      await expect(start).toBeDisabled();
      await message.press('Enter');
      await expect(message).toHaveValue('Review the login flow');
      await expect(page.getByRole('heading', { level: 1, name: 'What should we work on?' })).toBeVisible();
    } finally {
      release();
    }
    await expect(composer.getByRole('group', { name: 'Pipeline for this message' })).toContainText('then Prime Agent continues the chat');
    await expect(start).toBeEnabled();
    await start.click();
    await expect(page.getByRole('article', { name: 'Pipeline run: Code review' })).toBeVisible({ timeout: 30_000 });
  });

  test('choosing in the picker ends the wait at once and the choice stands', async ({ lab, page }) => {
    await lab.open();
    await chooseReviewPipeline(lab, page);
    const { release, reads } = await restartWithSlowPipelineRead(page);
    const composer = home(page);
    const start = composer.getByRole('button', { name: 'Start chat' });
    try {
      await expect(lab.sidebar).toBeVisible({ timeout: 30_000 });
      await expect.poll(reads).toBeGreaterThan(0);
      await composer.getByRole('textbox', { name: 'Message' }).fill('Talk to the harness');
      await expect(start).toBeDisabled();
      await composer.getByRole('button', { name: 'Pi', exact: true }).click();
      await page.getByRole('combobox', { name: 'Who answers' }).fill('Codex');
      await lab.option(/^Codex/).click();
      await expect(start).toBeEnabled();
    } finally {
      release();
    }
    // The late answer about the remembered pipeline does not take the person's choice back.
    await page.waitForTimeout(500);
    await expect(composer.getByRole('button', { name: 'Codex', exact: true })).toBeVisible();
    await expect(composer.getByRole('group', { name: 'Pipeline for this message' })).toHaveCount(0);
  });
});

test.describe('pipeline code that cannot load', () => {
  // The refused module request is logged by the browser.
  test.use({ allowConsoleErrors: true });
  const CODE = '**/src/app/chatPipelines/pipelineCode.ts*';
  const FAILED = 'Pipelines could not be loaded. Try again.';

  test('a new chat still talks directly, and the project keeps the pipeline it remembered', async ({ lab, page }) => {
    test.slow(); // Three starts of the lab.
    await lab.open();
    const composer = home(page);
    await composer.getByRole('button', { name: 'Pi', exact: true }).click();
    await page.getByRole('combobox', { name: 'Who answers' }).fill('Code review');
    await lab.option(/^Code review/).click();
    await expect(composer.getByRole('group', { name: 'Pipeline for this message' })).toBeVisible();

    // A restart without the pipeline code: a chat can only talk directly.
    await page.route(CODE, (route) => route.abort());
    await page.reload();
    await expect(lab.sidebar).toBeVisible({ timeout: 30_000 });
    await expect(composer.getByTitle(FAILED)).toBeEnabled();
    await expect(composer.getByRole('group', { name: 'Pipeline for this message' })).toHaveCount(0);
    await composer.getByRole('textbox', { name: 'Message' }).fill('Say hello without a pipeline');
    await composer.getByRole('button', { name: 'Start chat' }).click();
    await expect(page.getByRole('region', { name: 'Conversation messages' })).toContainText('Say hello without a pipeline');

    // That start was forced, not chosen: with the code back the project starts with its pipeline.
    await page.unroute(CODE);
    await page.reload();
    await expect(lab.sidebar).toBeVisible({ timeout: 30_000 });
    await lab.nav('New chat').click();
    await expect(composer.getByRole('button', { name: 'Code review', exact: true })).toBeVisible();
  });

  test('the chip loads the code again and the picker comes back', async ({ lab, page }) => {
    await page.route(CODE, (route) => route.abort());
    await lab.open();
    // The chip retries with a second import(). An engine that keeps a failed module fetch until the
    // page reloads cannot fetch it again (Playwright's bundled Chromium on CI); Edge and WebView2 can.
    // The probe asks the engine itself instead of guessing from its name.
    const probe = '/__module-retry-probe.js';
    const imports = (): Promise<boolean> =>
      page.evaluate<boolean>(`import(${JSON.stringify(probe)}).then(() => true, () => false)`);
    await page.route(`**${probe}`, (route) => route.abort());
    expect(await imports()).toBe(false);
    await page.unroute(`**${probe}`);
    await page.route(`**${probe}`, (route) => route.fulfill({ contentType: 'text/javascript', body: 'export default 1;' }));
    const refetches = await imports();
    await page.unroute(`**${probe}`);
    test.skip(!refetches, 'This engine keeps a failed module fetch until the page reloads.');
    const composer = home(page);
    await expect(composer.getByTitle(FAILED)).toBeEnabled();

    await page.unroute(CODE);
    await composer.getByTitle(FAILED).click();
    await expect(composer.getByTitle(FAILED)).toHaveCount(0);
    await composer.getByRole('button', { name: 'Pi', exact: true }).click();
    await expect(page.getByRole('combobox', { name: 'Who answers' })).toBeVisible();
  });

});

test.describe('finding and continuing pipelines (ADR-078)', () => {
  test('a new chat lists the project’s pipelines under the composer, and More opens the picker on its Pipelines tab', async ({ lab, page }) => {
    await lab.open();
    const composer = home(page);
    const row = page.getByRole('group', { name: 'Start with a pipeline' });
    await expect(row).toBeVisible();
    await expect(row.getByRole('button', { name: 'Code review', exact: true })).toBeVisible();
    // Only a few pipelines are named (the rest are behind More), and the row is in the page's tab order.
    expect(await row.getByRole('button').count()).toBeLessThanOrEqual(4);

    await row.getByRole('button', { name: 'More…' }).click();
    await expect(page.getByRole('combobox', { name: 'Who answers' })).toBeFocused();
    await expect(page.getByRole('group', { name: 'Executor type' }).getByRole('radio', { name: 'Pipelines' })).toBeChecked();
    await page.keyboard.press('Escape');

    // Choosing one selects it for the message, and the row gives way to the pipeline's own bar.
    await row.getByRole('button', { name: 'Code review', exact: true }).click();
    await expect(composer.getByRole('group', { name: 'Pipeline for this message' })).toBeVisible();
    await expect(row).toHaveCount(0);
    // The person keeps typing where they were: choosing a chip does not take the focus away.
    await expect(composer.getByRole('textbox', { name: 'Message' })).toBeFocused();
  });

  test('a finished run can be continued in a chat, and the run then leads back to that chat', async ({ lab, page }) => {
    test.slow();
    await lab.open();
    const runs = await lab.openRuns();
    await runs.getByRole('button', { name: /^Succeeded Code review/ }).click();
    const run = page.getByRole('region', { name: 'Run' });
    const bar = run.getByRole('group', { name: 'Talk to the agent about this run' });
    await expect(bar.getByRole('button', { name: 'Continue in a chat' })).toBeVisible();
    await bar.getByRole('button', { name: 'Continue in a chat' }).click();

    // An ordinary chat with the agent that answered, holding the run as a card; nothing was started.
    const card = page.getByRole('article', { name: 'Pipeline run: Code review' });
    await expect(card).toBeVisible({ timeout: 30_000 });
    await expect(card).toContainText('Succeeded');
    await expect(page.getByText('The next message hands the pipeline result to Prime Agent.')).toBeVisible();
    await page.getByRole('textbox', { name: 'Message' }).fill('Make the summary shorter');
    await page.getByRole('button', { name: 'Send', exact: true }).click();
    await expect(page.getByRole('region', { name: 'Conversation messages' }).getByText('Handed on the result of Code review')).toBeVisible();

    // The run remembers its chat: the same button now goes back instead of starting another one.
    const again = await lab.openRuns();
    await again.getByRole('button', { name: /^Succeeded Code review/ }).click();
    const back = page.getByRole('region', { name: 'Run' }).getByRole('group', { name: 'Talk to the agent about this run' });
    await expect(back.getByRole('button', { name: 'Back to the chat' })).toBeVisible();
    await expect(back.getByRole('button', { name: 'Continue in a chat' })).toHaveCount(0);
    await back.getByRole('button', { name: 'Back to the chat' }).click();
    await expect(page.getByRole('article', { name: 'Pipeline run: Code review' })).toBeVisible();
  });
});
