import assert from "node:assert/strict";
import { test } from "node:test";
import { lineAt } from "./lineAt.ts";

const line = (n: number, start_ms: number, end_ms: number) => ({ n, start_ms, end_ms });

test("a short reply over a long phrase does not take the cursor", () => {
  const lines = [line(1, 1000, 9000), line(2, 4000, 4500), line(3, 10_000, 12_000)];
  assert.equal(lineAt(lines, 4200), 1);
  assert.equal(lineAt(lines, 6000), 1);
});

test("a line that starts under a running one takes over when that one ends", () => {
  const lines = [line(1, 0, 3000), line(2, 2500, 6000)];
  assert.equal(lineAt(lines, 2800), 1);
  assert.equal(lineAt(lines, 3000), 2);
});

test("between lines it is the last one started, before the first none", () => {
  const lines = [line(1, 1000, 2000), line(2, 5000, 6000)];
  assert.equal(lineAt(lines, 999), null);
  assert.equal(lineAt(lines, 3000), 1);
  assert.equal(lineAt(lines, 9000), 2);
  assert.equal(lineAt([], 0), null);
});
