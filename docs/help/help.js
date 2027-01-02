// The drawings of the user guide, its index and its colours. The ranges are those of
// crates/gizmo-core/src/params.rs; times and speeds were measured on the emulated instrument.
"use strict";

const clamp = (v, lo = 0, hi = 1) => Math.min(hi, Math.max(lo, v));
const W = 800, H = 260, BASE = 220, TOP = 34, LEFT = 20, RIGHT = 780;
const across = t => LEFT + (RIGHT - LEFT) * t;
const path = pts => "M" + pts.map(([x, y]) => `${x.toFixed(1)} ${y.toFixed(1)}`).join("L");
const text = (x, y, s, anchor = "start") => `<text x="${x}" y="${y}" text-anchor="${anchor}">${s}</text>`;
const line = (x1, y1, x2, y2, c = "g") => `<path class="${c}" d="M${x1} ${y1}L${x2} ${y2}"/>`;
const seconds = s => (s < 1 ? `${(s * 1000).toFixed(0)} ms` : `${s.toFixed(1)} s`);

// An envelope's time doubles every ten steps.
const stage = v => 0.053 * 2 ** (v / 10);
// Cycles a second at some settings of the LFO's RATE, and a line between them.
const RATES = [[0, 0], [10, 0.37], [20, 0.7], [40, 2.4], [60, 5], [80, 7.6], [99, 20]];
const rate = v => {
  const i = clamp(RATES.findLastIndex(([at]) => at <= v), 0, RATES.length - 2);
  const [[a, x], [b, y]] = [RATES[i], RATES[i + 1]];
  return x + ((y - x) * (v - a)) / (b - a);
};
const wave = t => 1 - 4 * Math.abs(((t + 0.25) % 1) - 0.5);
const sine = t => Math.sin(2 * Math.PI * t);
const SHAPES = [
  ["TRIANGLE", wave], ["SINE+TRI", t => (wave(t) + sine(t)) / 2], ["SINE", sine],
  ["POS TRIANGLE", t => (wave((t + 0.25) % 1) + 1) / 2], ["POS SINE", t => (1 + sine(t)) / 2],
  ["SAWTOOTH", t => 2 * t - 1], ["SQUARE", t => (t < 0.5 ? 1 : 0)], ["POS SAW", t => t], ["RAMP", t => 1 - t],
];
const MODES = ["2POLE LP / 2POLE HP", "3POLE LP / 1POLE HP", "2POLE LP / 2POLE LP", "3POLE LP / 1POLE LP",
  "RESONANT LP / LP", "RESONANT BP / BP", "BYPASS"];

const TOYS = {
  wave: {
    name: "A chain of frames, and the one you hear now (a made-up wave)",
    knobs: [["START", 0, 127, 20], ["MOD AMOUNT", -127, 127, 64], ["WHAT MOVES IT", 0, 100, 50]],
    say: (v, k) => (k === 2 ? `${v} %` : String(v)),
    draw([start, amount, moved]) {
      const count = 16, last = count - 1;
      const now = clamp((start + (amount * moved) / 100) / 127) * last;
      const frame = (at, x, w, mid, h) => {
        const pts = [];
        for (let i = 0; i <= 90; i++) {
          const t = i / 90;
          const v = (1 - 2 * t) * 0.55 + Math.sin(2 * Math.PI * t * (2 + at)) * 0.45 * (1 - t);
          pts.push([x + w * t, mid - h * v]);
        }
        return path(pts);
      };
      let out = "";
      for (let i = 0; i < count; i++) {
        const near = Math.round(now) === i;
        out += `<path class="${near ? "wave" : "thin"}" d="${frame(i, 24 + i * 47.4, 38, 80, 24)}"/>`;
      }
      const x = 43 + now * 47.4;
      return out + line(LEFT, 118, RIGHT, 118) + `<circle class="dot" cx="${x.toFixed(1)}" cy="118" r="6"/>`
        + [0, 1, 2].map(i => `<path class="wave" d="${frame(now, LEFT + i * 253.3, 253.3, 188, 48)}"/>`).join("");
    },
  },
  filter: {
    name: "What passes, from low to high (a sketch)",
    knobs: [["MODE", 0, 6, 4], ["CUTOFF 1", 0, 127, 74], ["CUTOFF 2", 0, 127, 88], ["RESONANCE", 0, 50, 30]],
    say: (v, k) => (k === 0 ? `${v} ${MODES[v]}` : String(v)),
    draw([mode, c1, c2, res]) {
      const hz = c => 27 * 2 ** (c / 10.8);
      const low = (f, c) => 1 / Math.sqrt(1 + (f / hz(c)) ** 2);
      const high = (f, c) => (f / hz(c)) / Math.sqrt(1 + (f / hz(c)) ** 2);
      const pair = (f, c, band) => {
        const x = f / hz(c), q = 0.7 * 12 ** (res / 50);
        return (band ? x / q : 1) / Math.hypot(1 - x * x, x / q);
      };
      const gain = f => [
        () => low(f, c1) ** 2 * high(f, c2) ** 2,
        () => low(f, c1) ** 3 * high(f, c2),
        () => low(f, c1) ** 2 * low(f, c2) ** 2,
        () => low(f, c1) ** 3 * low(f, c2),
        () => pair(f, c1, false) * pair(f, c2, false),
        () => pair(f, c1, true) * pair(f, c2, true),
        () => 1,
      ][mode]();
      const pts = [];
      for (let i = 0; i <= 400; i++) {
        const db = 20 * Math.log10(Math.max(gain(20 * 1000 ** (i / 400)), 1e-6));
        pts.push([across(i / 400), clamp(110 - db * 2.2, TOP, BASE)]);
      }
      const marks = [[100, "100 Hz"], [1000, "1 kHz"], [10000, "10 kHz"]].map(([f, name]) => {
        const x = across(Math.log10(f / 20) / 3).toFixed(1);
        return line(x, TOP, x, BASE) + text(x, H - 14, name, "middle");
      }).join("");
      return marks + `<path class="area" d="${path([[LEFT, BASE], ...pts, [RIGHT, BASE]])}Z"/><path class="wave" d="${path(pts)}"/>`;
    },
  },
  env: {
    name: "An envelope, from pressing a key to after letting it go",
    knobs: [["ATTACK", 0, 99, 30], ["ATTACK LEVEL", 0, 127, 127], ["TIME 2", 0, 99, 24], ["LEVEL 2", 0, 127, 84],
      ["TIME 3", 0, 99, 30], ["LEVEL 3", 0, 127, 104], ["DECAY", 0, 99, 34], ["SUSTAIN", 0, 127, 60], ["RELEASE", 0, 99, 38]],
    say: (v, k) => ([0, 2, 4, 6, 8].includes(k) ? `${v}, ${seconds(stage(v))}` : String(v)),
    draw([a, al, t2, l2, t3, l3, d, s, r]) {
      const times = [a, t2, t3, d].map(stage), hold = Math.max(0.4, times.reduce((x, y) => x + y) * 0.25);
      const all = [...times, hold, stage(r)], levels = [al, l2, l3, s, s, 0];
      const total = all.reduce((x, y) => x + y), y = l => BASE - (l / 127) * (BASE - TOP - 10);
      const pts = [[LEFT, BASE]];
      let at = 0;
      all.forEach((t, i) => { at += t; pts.push([across(at / total), y(levels[i])]); });
      const off = pts[5][0];
      return `<path class="area" d="${path(pts)}Z"/>` + line(off, TOP, off, BASE) + text(off - 6, H - 14, "key let go", "end")
        + line(LEFT, BASE, RIGHT, BASE) + `<path class="wave" d="${path(pts)}"/>`
        + pts.slice(1, 5).concat([pts[6]]).map(([px, py]) => `<circle class="dot" cx="${px.toFixed(1)}" cy="${py.toFixed(1)}" r="5"/>`).join("")
        + text(RIGHT, H - 14, seconds(total), "end");
    },
  },
  lfo: {
    name: "Four seconds of the LFO",
    knobs: [["SHAPE", 0, 8, 0], ["RATE", 0, 99, 30], ["DEPTH", 0, 127, 100]],
    say: (v, k) => (k === 0 ? SHAPES[v][0] : k === 1 ? `${v}, ${rate(v) < 10 ? rate(v).toFixed(1) : rate(v).toFixed(0)} Hz` : String(v)),
    draw([shape, speed, depth]) {
      const mid = (TOP + BASE) / 2, f = rate(speed), pts = [];
      for (let i = 0; i <= 1520; i++) {
        const t = (i / 1520) * 4;
        const v = SHAPES[shape][1]((t * f) % 1) * (depth / 127);
        pts.push([across(i / 1520), mid - v * 84]);
      }
      return line(LEFT, mid, RIGHT, mid) + `<path class="wave" d="${path(pts)}"/>` + text(LEFT, H - 14, "0") + text(RIGHT, H - 14, "4 s", "end");
    },
  },
};

function toy(root, spec) {
  const at = spec.knobs.map(k => k[3]);
  const slider = ([name, lo, hi, now]) => `<label><span>${name}</span><output></output><input type="range" min="${lo}" max="${hi}" step="1" value="${now}" aria-label="${name}"></label>`;
  root.style.setProperty("--n", spec.knobs.length === 9 ? 5 : spec.knobs.length);
  root.innerHTML = `<svg viewBox="0 0 ${W} ${H}" role="img" aria-label="${spec.name}">${text(LEFT, 20, spec.name)}<g></g></svg>
    <div class="read">${spec.knobs.map(slider).join("")}</div>`;
  const picture = root.querySelector("g"), outputs = root.querySelectorAll("output"), inputs = root.querySelectorAll("input");
  const show = () => {
    at.forEach((v, k) => {
      outputs[k].textContent = spec.say(v, k);
      inputs[k].setAttribute("aria-valuetext", spec.say(v, k));
    });
    picture.innerHTML = spec.draw(at);
  };
  inputs.forEach((input, k) => input.addEventListener("input", () => { at[k] = +input.value; show(); }));
  show();
}
for (const root of document.querySelectorAll(".toy")) toy(root, TOYS[root.dataset.toy]);

// A number on the drawing and its line in the legend light up together.
for (const a of document.querySelectorAll(".front a")) {
  const own = document.querySelector(a.getAttribute("href"));
  for (const el of [a, own]) {
    el.addEventListener("pointerenter", () => [a, own].forEach(x => x.classList.add("hot")));
    el.addEventListener("pointerleave", () => [a, own].forEach(x => x.classList.remove("hot")));
  }
}

// Dark as the editor is, or light.
const looks = document.querySelectorAll(".look button");
const look = light => {
  document.documentElement.classList.toggle("light", light);
  looks.forEach(b => b.setAttribute("aria-pressed", String((b.dataset.look === "light") === light)));
};
looks.forEach(b => b.addEventListener("click", () => {
  look(b.dataset.look === "light");
  try { localStorage.setItem("look", b.dataset.look); } catch { /* not kept */ }
}));
look(document.documentElement.classList.contains("light"));

// The index follows the page.
const links = new Map([...document.querySelectorAll(".index a")].map(a => [a.getAttribute("href").slice(1), a]));
const parts = [...links.keys()].map(id => document.getElementById(id));
let here = null;
const follow = () => {
  const end = innerHeight + scrollY >= document.documentElement.scrollHeight - 4;
  const now = end ? parts.at(-1) : parts.findLast(p => p.getBoundingClientRect().top < 160);
  const a = now ? links.get(now.id) : null;
  if (a === here) return;
  here?.classList.remove("here");
  here = a;
  if (!a) return;
  a.classList.add("here");
  const list = a.parentElement;
  if (list.scrollWidth > list.clientWidth) list.scrollLeft = a.offsetLeft - 20;
};
addEventListener("scroll", follow, { passive: true });
follow();
