import assert from "node:assert/strict";
import { test } from "node:test";
import { manifestVersion } from "../manifest-version.mjs";

test("X.Y.Z stays as it is", () => {
  assert.equal(manifestVersion("0.4.12"), "0.4.12");
});

test("X.Y.Z+N becomes X.Y.Z.N", () => {
  assert.equal(manifestVersion("0.4.12+7"), "0.4.12.7");
});

test("a value outside the release version format is refused", () => {
  for (const bad of ["", "1.2", "v1.2.3", "1.2.3-beta.1", "1.2.3+", "1.2.3+x", "1.2.3.4", " 1.2.3", "1.2.3\n", "1.2.3+1+2", "01.2.3", "1.02.3", "1.2.03", "1.2.3+01", "00.0.0"]) {
    assert.throws(() => manifestVersion(bad), /invalid extension version/, JSON.stringify(bad));
  }
});

test("zero is a valid part, other parts have no leading zeros", () => {
  assert.equal(manifestVersion("0.0.0"), "0.0.0");
  assert.equal(manifestVersion("10.20.30+40"), "10.20.30.40");
});

test("each part fits Chrome's limit of 65535", () => {
  assert.equal(manifestVersion("65535.0.1+65535"), "65535.0.1.65535");
  assert.throws(() => manifestVersion("65536.0.0"), /invalid extension version/);
  assert.throws(() => manifestVersion("1.2.3+65536"), /invalid extension version/);
});
