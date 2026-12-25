// Plays a ramp through site/demo/speakers.js while the page stalls. Run: node web/speakers.test.mjs
import assert from "node:assert";
import { readFileSync } from "node:fs";

let Speakers;
globalThis.sampleRate = 48000;
globalThis.AudioWorkletProcessor = class { port = { postMessage: () => asks++ }; };
globalThis.registerProcessor = (_, found) => { Speakers = found; };
let asks = 0;
(0, eval)(readFileSync(new URL("../site/demo/speakers.js", import.meta.url), "utf8"));

/// Two minutes of sound, with the page busy for `stall` ms every second.
const play = (stall) => {
  asks = 0;
  const speakers = new Speakers();
  const heard = [];
  let made = 0;
  for (let ms = 0; ms < 120_000; ms += 128 / 48) {
    if (ms % 1000 >= stall) {
      for (; asks; asks--) {
        const block = new Float32Array(1024).fill(0.5).map((x, i) => x + (((made + (i % 512)) % 4800) / 48000));
        made += 512;
        speakers.port.onmessage({ data: block });
      }
    }
    const out = [new Float32Array(128), new Float32Array(128)];
    speakers.process([], [out]);
    heard.push(...out[0]);
  }
  const gaps = heard.filter((x, i) => i > 48000 && x === 0 && heard[i - 1] !== 0).length;
  const jump = heard.reduce((most, x, i) => Math.max(most, i ? Math.abs(x - heard[i - 1]) : 0), 0);
  return { gaps, jump };
};

assert.deepEqual(play(0).gaps, 0);
assert.deepEqual(play(100).gaps, 0, "a short stall is covered");
const slow = play(200);
assert(slow.gaps <= 1, `a longer stall is covered after the first time, not ${slow.gaps} gaps`);
assert(slow.jump < 0.11, `gaps ease in and out, not a jump of ${slow.jump}`);
