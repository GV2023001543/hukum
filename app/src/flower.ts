import type { Phase } from "./common.js";

type Kind = Phase["kind"];
type Pen = CanvasRenderingContext2D;

/** The flower is this wide in a canvas of this size. The rest is its light. */
const SIZE = 170;
const RADIUS = 59;
const FRAME = 1000 / 40;
/** How fast it moves: turning, and changing its form. */
const SPEED: Record<Kind, number> = { idle: 0, listening: 1, recognizing: 2.2, working: 2.2, speaking: 1.2 };

/** A closed curve around the middle. Each wave is [how many, how strong, where it starts]. */
function curve(radius: number, waves: [count: number, strength: number, start: number][]): Path2D {
  const path = new Path2D();
  const steps = 120;
  for (let step = 0; step < steps; step++) {
    const angle = (step / steps) * Math.PI * 2;
    const r = waves.reduce((sum, [count, strength, start]) => sum + strength * Math.cos(count * angle + start), 1) * radius;
    path.lineTo(Math.cos(angle) * r, Math.sin(angle) * r);
  }
  path.closePath();
  return path;
}

function shade(pen: Pen, radius: number, stops: [at: number, color: string][]): CanvasGradient {
  const gradient = pen.createRadialGradient(0, 0, 0, 0, 0, radius);
  for (const [at, color] of stops) gradient.addColorStop(at, color);
  return gradient;
}

/** One picture. `time` moves the form, `level` (0 to 1) is how loud the voice is. */
export function paint(pen: Pen, scale: number, time: number, level: number): void {
  const R = RADIUS;
  pen.setTransform(scale, 0, 0, scale, (SIZE / 2) * scale, (SIZE / 2) * scale);
  pen.clearRect(-SIZE / 2, -SIZE / 2, SIZE, SIZE);
  const outline = curve(R * 0.935, [[6, 0.083 + level * 0.03, 0], [12, -0.018, 0]]);

  // The light around it.
  pen.save();
  pen.shadowColor = `rgb(60 180 255 / ${0.75 + level * 0.25})`;
  pen.shadowBlur = (13 + level * 8) * scale;
  pen.fillStyle = "#8fdcff";
  pen.fill(outline);
  pen.restore();

  pen.save();
  pen.clip(outline);
  pen.fillStyle = shade(pen, R, [[0, "#1c9df3"], [0.4, "#22bdfb"], [0.62, "#3fc9ff"], [0.8, "#9fdfff"], [0.93, "#e2f5ff"], [1, "#ffffff"]]);
  pen.fillRect(-R, -R, R * 2, R * 2);

  pen.filter = `blur(${1.1 * scale}px)`;
  // Six petals of thin glass that lie over each other.
  for (let petal = 0; petal < 6; petal++) {
    const angle = (petal * Math.PI) / 3 + Math.sin(time * 0.5 + petal * 1.7) * 0.09;
    pen.save();
    pen.translate(Math.cos(angle) * R * 0.58, Math.sin(angle) * R * 0.58);
    const size = R * 0.46;
    pen.beginPath();
    pen.arc(0, 0, size, 0, Math.PI * 2);
    pen.fillStyle = shade(pen, size, [[0, "rgb(120 190 255 / 0.22)"], [0.6, "rgb(170 220 255 / 0.12)"], [1, "rgb(255 255 255 / 0.32)"]]);
    pen.fill();
    pen.restore();
  }
  // Water inside.
  const blobs: [size: number, count: number, turn: number, x: number, y: number, color: string][] = [
    [0.4, 2, 0.31, 0.12, -0.24, "rgb(40 214 255 / 0.55)"],
    [0.36, 3, -0.27, 0.22, 0.2, "rgb(66 165 255 / 0.4)"],
    [0.34, 2, 0.23, -0.24, 0.16, "rgb(40 190 255 / 0.5)"],
    [0.32, 3, 0.4, -0.12, -0.24, "rgb(30 160 245 / 0.42)"],
  ];
  for (const [size, count, turn, x, y, color] of blobs) {
    pen.save();
    pen.rotate(time * turn);
    pen.translate(x * R, y * R);
    pen.fillStyle = color;
    pen.fill(curve(R * size, [[count, 0.16, time * turn * 2], [count + 1, 0.08, time]]));
    pen.restore();
  }
  pen.filter = `blur(${0.5 * scale}px)`;
  // The deep blue heart. It grows with the voice.
  const heart = 1 + level * 0.45;
  pen.rotate(time * 0.45);
  pen.fillStyle = "rgb(26 150 242 / 0.6)";
  pen.fill(curve(R * 0.4 * heart, [[2, 0.24, 0.3 + time * 0.6], [3, 0.08, time]]));
  pen.fillStyle = shade(pen, R * 0.45, [[0, "#0f72e6"], [1, "#1a8df0"]]);
  pen.fill(curve(R * 0.29 * heart, [[3, 0.17, 1.4 + time * 0.8], [2, 0.09, -time * 0.5]]));
  pen.restore();

  // The white edge, soft on the inside.
  pen.save();
  pen.clip(outline);
  pen.shadowColor = "#ffffff";
  pen.shadowBlur = 12 * scale;
  pen.strokeStyle = "rgb(255 255 255 / 0.55)";
  pen.lineWidth = 4;
  pen.stroke(outline);
  pen.restore();
  pen.strokeStyle = "#f4fcff";
  pen.lineWidth = 1.3;
  pen.stroke(outline);
}

export class Flower {
  private kind: Kind = "idle";
  private time = 0.6;
  private level = 0;
  private heard = 0;
  private last = 0;
  private running = false;
  private readonly still = matchMedia("(prefers-reduced-motion: reduce)");

  constructor(private readonly canvas: HTMLCanvasElement) {
    this.draw();
    // Another screen can have another scale.
    window.addEventListener("resize", () => this.draw());
  }

  /** At rest it does not move, so it costs nothing. */
  set(kind: Kind): void {
    this.kind = kind;
    if (kind !== "listening") this.heard = 0;
    if (!this.running) {
      this.running = true;
      this.last = performance.now();
      requestAnimationFrame(this.step);
    }
  }

  hear(level: number): void {
    this.heard = level;
  }

  private readonly step = (now: number): void => {
    const passed = now - this.last;
    if (passed >= FRAME) {
      this.last = now;
      const speaks = this.kind === "speaking" ? 0.25 + 0.22 * Math.sin(now / 170) : 0;
      const wanted = Math.max(this.heard, speaks);
      this.level += (wanted - this.level) * 0.35;
      if (!this.still.matches) this.time += (Math.min(passed, 100) / 1000) * SPEED[this.kind];
      this.draw();
    }
    this.running = this.kind !== "idle" || this.level > 0.01;
    if (this.running) requestAnimationFrame(this.step);
  };

  private draw(): void {
    const scale = Math.max(1, devicePixelRatio);
    const size = Math.round(SIZE * scale);
    if (this.canvas.width !== size) this.canvas.width = this.canvas.height = size;
    const pen = this.canvas.getContext("2d");
    if (pen) paint(pen, scale, this.time, this.still.matches ? 0 : this.level);
  }
}
