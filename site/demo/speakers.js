// Plays the demo's sound on the browser's audio thread, so a busy page doesn't break it up.
// It asks the page for each block as it needs it, and keeps enough waiting to cover a pause.
registerProcessor("speakers", class extends AudioWorkletProcessor {
  blocks = [];
  at = 0; // position in the first block
  waiting = 0; // samples ready to play
  asked = 0; // blocks on their way
  ready = 0.15; // seconds of sound to keep waiting
  playing = false;
  level = 0; // eases in and out around a gap, so it never clicks
  last = [0, 0];

  constructor() {
    super();
    this.port.onmessage = ({ data }) => {
      this.asked--;
      this.blocks.push(data);
      this.waiting += data.length / 2;
    };
  }

  process(_, [[left, right]]) {
    const target = this.ready * sampleRate;
    if (this.waiting >= target) this.playing = true;
    for (let i = 0; i < left.length; i++) {
      if (this.playing && !this.waiting) {
        // The page was busy for longer than the sound that was waiting. Keep more from now on.
        this.playing = false;
        this.ready = Math.min(this.ready * 1.6, 0.4);
      }
      if (this.playing) {
        const block = this.blocks[0];
        const half = block.length / 2;
        this.last = [block[this.at], block[half + this.at]];
        this.waiting--;
        if (++this.at === half) {
          this.blocks.shift();
          this.at = 0;
        }
        this.level = Math.min(1, this.level + 0.004);
      } else {
        this.level = Math.max(0, this.level - 0.004);
      }
      left[i] = this.last[0] * this.level;
      right[i] = this.last[1] * this.level;
    }
    for (let ahead = this.waiting + this.asked * 512; ahead < this.ready * sampleRate + 512; ahead += 512) {
      this.asked++;
      this.port.postMessage(null);
    }
    return true;
  }
});
