"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const webmFile = require("../../stellarisdashboard/dashboard_app/assets/webm.js");

const MASTERS = new Set([0x1a45dfa3, 0x18538067, 0x1549a966, 0x1654ae6b, 0xae, 0xe0, 0x1c53bb6b, 0xbb, 0xb7, 0x1f43b675]);

// Reads EBML elements: [{id, start, data, children}], start: the position of the element in the file.
function parse(bytes, offset = 0) {
  const elements = [];
  let i = 0;
  const vint = (keepMarker) => {
    const length = Math.clz32(bytes[i]) - 23;
    let value = keepMarker ? bytes[i] : bytes[i] & (0xff >> length);
    for (let k = 1; k < length; k++) value = value * 256 + bytes[i + k];
    i += length;
    return value;
  };
  while (i < bytes.length) {
    const start = offset + i;
    const id = vint(true);
    const size = vint(false);
    assert.ok(i + size <= bytes.length, "an element ends inside its parent");
    const data = bytes.subarray(i, i + size);
    elements.push({ id, start, dataStart: offset + i, data, children: MASTERS.has(id) ? parse(data, offset + i) : [] });
    i += size;
  }
  return elements;
}

const all = (elements, id) => elements.filter((e) => e.id === id);
const child = (element, ...path) => path.reduce((e, id) => all(e.children, id)[0], element);
const uint = (element) => Number(Buffer.from(element.data).readBigUInt64BE());

function write(frames, frameMs = 100) {
  const parts = webmFile({ width: 640, height: 480, frameMs }, frames);
  return parse(new Uint8Array(Buffer.concat(parts)));
}

const frame = (time, key) => ({ time, key, data: new Uint8Array([time & 255, 7]) });

test("the file has a header, a duration and a track", () => {
  const [header, segment, ...rest] = write([frame(0, true), frame(100, false)]);
  assert.equal(rest.length, 0);
  assert.equal(Buffer.from(child(header, 0x4282).data).toString(), "webm");
  assert.equal(Buffer.from(child(segment, 0x1549a966, 0x4489).data).readDoubleBE(), 200);
  const track = child(segment, 0x1654ae6b, 0xae);
  assert.equal(Buffer.from(child(track, 0x86).data).toString(), "V_VP9");
  assert.equal(uint(child(track, 0x23e383)), 100e6);
  assert.equal(uint(child(track, 0xe0, 0xb0)), 640);
  assert.equal(uint(child(track, 0xe0, 0xba)), 480);
});

test("each key frame starts a cluster, and the cues point to them", () => {
  const frames = [0, 100, 200, 300, 400].map((time) => frame(time, time % 200 === 0));
  const [, segment] = write(frames);
  const clusters = all(segment.children, 0x1f43b675);
  assert.deepEqual(clusters.map((c) => uint(child(c, 0xe7))), [0, 200, 400]);
  const points = child(segment, 0x1c53bb6b).children;
  assert.deepEqual(points.map((p) => uint(child(p, 0xb3))), [0, 200, 400]);
  assert.deepEqual(
    points.map((p) => uint(child(p, 0xb7, 0xf1)) + segment.dataStart),
    clusters.map((c) => c.start)
  );
  const blocks = clusters.flatMap((c) =>
    all(c.children, 0xa3).map(({ data }) => ({
      time: uint(child(c, 0xe7)) + Buffer.from(data).readInt16BE(1),
      key: data[3] === 0x80,
      data: data.slice(4),
    }))
  );
  assert.deepEqual(blocks, frames);
});

test("a cluster ends before the block times overflow", () => {
  const [, segment] = write([frame(0, true), frame(32767, false), frame(32768, false)], 32767);
  assert.deepEqual(all(segment.children, 0x1f43b675).map((c) => uint(child(c, 0xe7))), [0, 32768]);
  assert.equal(child(segment, 0x1c53bb6b).children.length, 1); // only key frames can be sought
});
