import assert from "node:assert/strict";
import { test } from "node:test";
import { layoutMetrics, sameMetrics } from "../src/sw/screen-frame.ts";

function reported(device: number, css = 400): unknown {
  return {
    layoutViewport: { pageX: 0, pageY: 0, clientWidth: device, clientHeight: 300 },
    cssLayoutViewport: { pageX: 0, pageY: 0, clientWidth: css, clientHeight: 300 },
    cssVisualViewport: { pageX: 0, pageY: 0, clientWidth: css, clientHeight: 300, scale: 1, zoom: 1 },
  };
}

test("the pixel ratio is the device width of the layout viewport over its CSS width", () => {
  assert.equal(layoutMetrics(reported(400))?.pixelRatio, 1);
  assert.equal(layoutMetrics(reported(800))?.pixelRatio, 2);
  assert.equal(layoutMetrics(reported(500))?.pixelRatio, 1.25);
});

test("metrics without a device width of the layout viewport are incomplete", () => {
  const { cssLayoutViewport, cssVisualViewport } = reported(800) as Record<string, unknown>;
  assert.equal(layoutMetrics({ cssLayoutViewport, cssVisualViewport }), null);
  assert.equal(layoutMetrics(reported(0)), null);
});

test("another pixel ratio is another view", () => {
  const one = layoutMetrics(reported(400));
  const two = layoutMetrics(reported(800));
  assert.ok(one !== null && two !== null);
  assert.equal(sameMetrics(one, one), true);
  assert.equal(sameMetrics(one, two), false);
});
