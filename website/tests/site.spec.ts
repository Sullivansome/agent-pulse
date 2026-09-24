import { test, expect } from '@playwright/test';
import AxeBuilder from '@axe-core/playwright';
import metadata from '../plugin.json' with { type: 'json' };

test('Market discovery serves the same content and real renderer previews', async ({ page, request }) => {
  await page.goto('/');
  await expect(page.locator('link[rel=island-plugin]')).toHaveAttribute('href', '/.well-known/island-plugin.json');
  const response = await request.get('/.well-known/island-plugin.json');
  expect(response.status()).toBe(200);
  expect(response.headers()['content-type']).toContain('application/json');
  expect(await response.json()).toEqual(metadata);
  expect(Buffer.byteLength(await response.text())).toBeLessThan(65536);
  for (const feature of metadata.features) await expect(page.getByRole('heading', { name: feature.title })).toBeVisible();
  for (const preview of metadata.previews) {
    expect(new URL(preview.url).origin).toBe(new URL(metadata.links.homepage).origin);
    const image = await request.get(new URL(preview.url).pathname);
    expect(image.status()).toBe(200);
    expect(image.headers()['content-type']).toContain('image/png');
  }
});

for (const width of [320, 375, 414, 768, 1280, 1440]) {
  test(`layout fits ${width}px with readable controls and real images`, async ({ page }, testInfo) => {
    await page.setViewportSize({ width, height: 900 });
    await page.goto('/');
    await page.evaluate(() => document.fonts.ready);
    const layout = await page.evaluate(() => ({
      overflow: document.documentElement.scrollWidth > innerWidth,
      clipped: [...document.querySelectorAll<HTMLElement>('main p, h1, h2, h3, section, figure, .button, .text-link, .command-block')].filter(el => {
        if (!el.checkVisibility()) return false;
        const r = el.getBoundingClientRect(); return r.left < -1 || r.right > innerWidth + 1;
      }).map(el => el.className || el.tagName),
      wrapped: [...document.querySelectorAll<HTMLElement>('button, nav a, .button, .text-link')].filter(el => {
        if (!el.checkVisibility()) return false;
        const range = document.createRange(); range.selectNodeContents(el);
        const lines = [...range.getClientRects()].filter(r => r.width > 0);
        return Math.max(...lines.map(r => r.top)) - Math.min(...lines.map(r => r.top)) > 12;
      }).map(el => el.textContent),
      brokenImages: [...document.images].filter(img => img.checkVisibility() && (!img.complete || !img.naturalWidth)).map(img => img.src),
    }));
    expect(layout).toEqual({ overflow: false, clipped: [], wrapped: [], brokenImages: [] });
    if (width >= 1280) {
      const preview = await page.locator('.preview-stage').boundingBox();
      expect(preview!.y + preview!.height).toBeLessThan(800);
    }
    await page.screenshot({ path: testInfo.outputPath(`agent-pulse-${width}.png`), fullPage: true });
  });
}

test('page and open navigation meet automated accessibility checks', async ({ page }) => {
  const errors: string[] = []; page.on('pageerror', e => errors.push(e.message));
  await page.goto('/');
  const audit = () => new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21aa']).analyze();
  expect((await audit()).violations).toEqual([]);
  await page.getByRole('button', { name: /Jump to/ }).click();
  expect((await audit()).violations).toEqual([]);
  expect(errors).toEqual([]);
});

test('previews switch by keyboard without moving the page or claiming live status', async ({ page }) => {
  await page.goto('/');
  for (const preview of metadata.previews) {
    const control = page.getByRole('button', { name: preview.label, exact: true });
    await control.focus(); const y = await page.evaluate(() => scrollY);
    await page.keyboard.press('Enter');
    await expect(control).toHaveAttribute('aria-pressed', 'true');
    await expect(page.getByAltText(preview.alt)).toBeVisible();
    await expect(page.locator('figcaption')).toHaveText(preview.caption);
    expect(await page.evaluate(() => scrollY)).toBe(y);
  }
  await expect(page.getByText('Renderer examples', { exact: true })).toBeVisible();
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await expect(page.locator('.preview-stage img:visible')).toHaveCSS('animation-name', 'none');
});

test('navigation supports filtering, no results, shortcuts, arrows and focus restoration', async ({ page }) => {
  await page.goto('/');
  const trigger = page.getByRole('button', { name: /Jump to/ });
  await trigger.click();
  const query = page.getByRole('searchbox', { name: 'Find a section' });
  await expect(query).toBeFocused();
  await query.fill('not-a-section');
  await expect(page.getByText('No matching sections. Try “setup” or “privacy”.')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(trigger).toBeFocused();
  await page.keyboard.press('Control+k');
  await expect(query).toBeFocused();
  await query.fill('privacy');
  await page.keyboard.press('ArrowDown');
  await expect(page.getByRole('dialog').getByRole('link', { name: /Status and privacy/ })).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(page.getByRole('dialog')).not.toBeVisible();
  await expect(page).toHaveURL(/#details$/);
});

test('setup search accepts the phrase advertised by the search hint', async ({ page }) => {
  for (const query of ['setup', 'set up', 'set-up']) {
    await page.goto('/');
    await page.getByRole('button', { name: 'Jump to a section' }).click();
    await page.getByRole('searchbox').fill(query);
    await expect(page.getByRole('dialog').getByRole('link', { name: /Set up Agent Pulse/ })).toBeVisible();
    await page.keyboard.press('Enter');
    await expect(page).toHaveURL(/#setup$/);
    await expect(page.getByRole('dialog')).not.toBeVisible();
  }
});

test('copy actions handle pending, success and blocked clipboard without changing commands', async ({ page, context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  await page.goto('/#setup');
  const button = page.getByRole('button', { name: 'Copy', exact: true }).first();
  await button.click();
  await expect(page.getByRole('button', { name: 'Copied ✓' })).toBeVisible();
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe('git clone https://github.com/Sullivansome/agent-pulse.git\ncd agent-pulse\n./scripts/package.sh');
  await page.evaluate(() => Object.defineProperty(navigator.clipboard, 'writeText', { value: () => new Promise(() => {}) , configurable: true }));
  await page.getByRole('button', { name: 'Copied ✓' }).click();
  await expect(page.getByRole('button', { name: 'Copying…' })).toBeDisabled();
  await page.reload();
  await page.evaluate(() => Object.defineProperty(navigator.clipboard, 'writeText', { value: () => Promise.reject(new Error('Denied')), configurable: true }));
  await page.getByRole('button', { name: 'Copy', exact: true }).first().click();
  await expect(page.getByText('Clipboard access was blocked. Select and copy the command above.')).toBeVisible();
  await expect(page.getByRole('button', { name: 'Try again' })).toBeEnabled();
});

test('all internal destinations and notices exist, with useful 404 recovery', async ({ page, request }) => {
  await page.goto('/');
  const hrefs = await page.locator('a[href]').evaluateAll(nodes => [...new Set(nodes.map(n => n.getAttribute('href')!))]);
  expect(hrefs.some(href => /^https:\/\/github\.com\/Sullivansome\/island(?:\/|$)/.test(href))).toBe(false);
  for (const href of hrefs.filter(href => href.startsWith('/') || href.startsWith('#'))) {
    const url = new URL(href, page.url());
    const response = await request.get(url.pathname);
    expect(response.status(), href).toBe(200);
    if (url.hash) expect(await response.text(), href).toContain(`id="${url.hash.slice(1)}"`);
  }
  expect((await page.goto('/missing/'))!.status()).toBe(404);
  await page.getByRole('link', { name: 'Back to Agent Pulse' }).click();
  await expect(page.getByRole('heading', { level: 1 })).toContainText('Keep your agents');
});

test('without JavaScript, setup, example content and native disclosures remain usable', async ({ browser }) => {
  const context = await browser.newContext({ javaScriptEnabled: false, viewport: { width: 320, height: 800 } });
  const page = await context.newPage();
  await page.goto('http://127.0.0.1:4329/');
  await expect(page.getByAltText(metadata.previews[0].alt)).toBeVisible();
  await expect(page.getByRole('button', { name: 'Working', exact: true })).toBeHidden();
  await page.getByRole('link', { name: 'Set up', exact: true }).click();
  await expect(page).toHaveURL(/#setup$/);
  await expect(page.getByText('./scripts/agent-pulse-setup.sh', { exact: true })).toBeVisible();
  await page.getByText('How do I disconnect?', { exact: true }).click();
  await expect(page.getByText('./scripts/agent-pulse-setup.sh --remove', { exact: true })).toBeVisible();
  await context.close();
});
