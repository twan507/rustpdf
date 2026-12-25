import test from "node:test";
import assert from "node:assert/strict";
import {
  FULL_FRAME_QUAD,
  isNoOpDropSlot,
  isValidQuad,
  magnifierCorner,
  moveItemToSlot,
  moveQuadCorner,
  moveQuadEdge,
} from "../src/utils/photoQuad.ts";

test("isValidQuad accepts convex clockwise quads and rejects self-intersecting or out-of-bounds", () => {
  assert.equal(isValidQuad(FULL_FRAME_QUAD), true);
  assert.equal(
    isValidQuad([
      [0.1, 0.1],
      [0.9, 0.12],
      [0.88, 0.92],
      [0.12, 0.9],
    ]),
    true,
  );
  // Bow-tie / self-intersecting (swapped TL and TR)
  assert.equal(
    isValidQuad([
      [0.9, 0.1],
      [0.1, 0.1],
      [0.9, 0.9],
      [0.1, 0.9],
    ]),
    false,
  );
  // Concave (TL pulled past diagonal BR-TR)
  assert.equal(
    isValidQuad([
      [0.7, 0.7],
      [0.9, 0.1],
      [0.9, 0.9],
      [0.1, 0.9],
    ]),
    false,
  );
  // Out of bounds
  assert.equal(
    isValidQuad([
      [-0.05, 0.1],
      [0.9, 0.1],
      [0.9, 0.9],
      [0.1, 0.9],
    ]),
    false,
  );
  // Collapsed area
  assert.equal(
    isValidQuad([
      [0.5, 0.5],
      [0.501, 0.5],
      [0.501, 0.501],
      [0.5, 0.501],
    ]),
    false,
  );
});

test("moveQuadCorner clamps to [0,1] and prevents self-intersection", () => {
  const start = [
    [0.1, 0.1],
    [0.9, 0.1],
    [0.9, 0.9],
    [0.1, 0.9],
  ];
  // Valid move
  const moved = moveQuadCorner(start, 0, 0.2, 0.25);
  assert.equal(isValidQuad(moved), true);
  assert.ok(Math.abs(moved[0][0] - 0.2) < 1e-4 && Math.abs(moved[0][1] - 0.25) < 1e-4);

  // Out of bounds clamps cleanly to [0, 1]
  const clamped = moveQuadCorner(start, 0, -0.5, -0.3);
  assert.equal(isValidQuad(clamped), true);
  assert.equal(clamped[0][0], 0);
  assert.equal(clamped[0][1], 0);

  // Pulling TL past BR (0.95, 0.95) must NOT produce a self-intersecting or concave quad
  const blocked = moveQuadCorner(start, 0, 0.95, 0.95);
  assert.equal(isValidQuad(blocked), true);
  assert.ok(blocked[0][0] < 0.85 && blocked[0][1] < 0.85);
});

test("moveQuadEdge translates both vertices, clamps to bounds, and prevents crossing opposite edge", () => {
  const start = [
    [0.15, 0.2],
    [0.85, 0.2],
    [0.85, 0.8],
    [0.15, 0.8],
  ];
  // Move top edge down by +0.1
  const down = moveQuadEdge(start, 0, 0, 0.1);
  assert.equal(isValidQuad(down), true);
  assert.ok(Math.abs(down[0][1] - 0.3) < 1e-4 && Math.abs(down[1][1] - 0.3) < 1e-4);

  // Push top edge way past bottom edge -> stays valid above bottom edge
  const pastBottom = moveQuadEdge(start, 0, 0, 0.95);
  assert.equal(isValidQuad(pastBottom), true);
  assert.ok(pastBottom[0][1] < start[3][1] && pastBottom[1][1] < start[2][1]);

  // Push top edge above 0 -> clamps to y >= 0
  const aboveTop = moveQuadEdge(start, 0, 0, -0.5);
  assert.equal(isValidQuad(aboveTop), true);
  assert.equal(aboveTop[0][1], 0);
  assert.equal(aboveTop[1][1], 0);
});

test("magnifierCorner stays opposite the dragged corner so it never covers it", () => {
  assert.equal(magnifierCorner([0.1, 0.1]), "bottom-right");
  assert.equal(magnifierCorner([0.9, 0.1]), "bottom-left");
  assert.equal(magnifierCorner([0.9, 0.9]), "top-left");
  assert.equal(magnifierCorner([0.1, 0.9]), "top-right");
});

test("moveItemToSlot matches drop indicator both moving up and moving down", () => {
  const list = ["A", "B", "C", "D"];
  // Moving down: before C -> right before C; after C -> right after C; after D -> end
  assert.deepEqual(moveItemToSlot(list, 0, 2, "before"), ["B", "A", "C", "D"]);
  assert.deepEqual(moveItemToSlot(list, 0, 2, "after"), ["B", "C", "A", "D"]);
  assert.deepEqual(moveItemToSlot(list, 0, 3, "after"), ["B", "C", "D", "A"]);
  // Moving up: before B -> right before B; after B -> right after B; before A -> start
  assert.deepEqual(moveItemToSlot(list, 3, 1, "before"), ["A", "D", "B", "C"]);
  assert.deepEqual(moveItemToSlot(list, 3, 1, "after"), ["A", "B", "D", "C"]);
  assert.deepEqual(moveItemToSlot(list, 3, 0, "before"), ["D", "A", "B", "C"]);
  // No-op slots leave order unchanged
  assert.equal(isNoOpDropSlot(1, 1, "before"), true);
  assert.equal(isNoOpDropSlot(1, 1, "after"), true);
  assert.equal(isNoOpDropSlot(1, 0, "after"), true);
  assert.equal(isNoOpDropSlot(1, 2, "before"), true);
  assert.deepEqual(moveItemToSlot(list, 1, 2, "before"), list);
});
