import test from "node:test";
import assert from "node:assert/strict";
import { effectIdempotencyKey } from "../dist/index.js";

test("effect idempotency key is stable across resumes and scoped per step", () => {
  const a = effectIdempotencyKey("exec-1", "tool:charge");
  const b = effectIdempotencyKey("exec-1", "tool:charge");
  assert.equal(a, "exec-1:tool:charge");
  assert.equal(a, b);
  assert.notEqual(a, effectIdempotencyKey("exec-1", "tool:refund"));
  assert.notEqual(a, effectIdempotencyKey("exec-2", "tool:charge"));
});
