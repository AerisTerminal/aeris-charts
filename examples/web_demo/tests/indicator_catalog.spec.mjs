import { test, expect } from "@playwright/test";

test("catalog exposes every categorized built-in indicator with working creation and removal", async ({ page }) => {
  await page.goto("/?backend=canvas2d");
  await page.waitForFunction(() => window.__demo_indicators);
  const ids = ["sma", "ema", "mtf_ema_4h", "volume", "volume_profile"];
  await expect(page.locator("#indicator_catalog .indicator-category")).toHaveCount(2);
  await expect(page.locator("#indicator_catalog input")).toHaveCount(ids.length);
  for (const id of ids) {
    await page.locator(`#${id}_toggle`).check();
    await expect(page.locator("#indicator_error")).toBeEmpty();
    const valid = await page.evaluate((id) => {
      const outputs = window.__demo_indicators.get(id).outputs;
      return id === "volume_profile"
        ? outputs[0].snapshot().bar_count > 0
        : outputs.every((output) => output.indicator_info() !== null && output.data().length > 0 &&
          (id !== "volume" || output.pane_index() > 0) &&
          (id !== "mtf_ema_4h" || output.indicator_info().mtf_interval_seconds === 14400));
    }, id);
    expect(valid, id).toBe(true);
    await page.locator(`#${id}_toggle`).uncheck();
    expect(await page.evaluate(() => window.__demo_indicators.size)).toBe(0);
  }
  await page.locator("#indicator_search").fill("volume profile");
  await expect(page.locator("#indicator_catalog label:visible")).toHaveCount(1);
  await expect(page.locator("#indicator_catalog .indicator-category:visible")).toHaveCount(1);
  await page.locator("#indicator_search").fill("momentum");
  expect(await page.locator("#indicator_catalog label:visible").count()).toBeGreaterThanOrEqual(6);
  await page.locator("#indicator_search").fill("no matching formula");
  await expect(page.locator("#indicator_empty")).toBeVisible();
});
