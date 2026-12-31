import type { Phase } from "./common.js";

type Kind = Phase["kind"];
type Pen = CanvasRenderingContext2D;

/** A drop of blue glass with waves of light in it. The canvas has this size, and the rest around the drop is its shine. */
const SIZE = 100;
const RADIUS = 30;
const FRAME = 1000 / 40;
/** How fast the light moves. */
const SPEED: Record<Kind, number> = { idle: 0, listening: 1, recognizing: 2.4, working: 2.4, speaking: 1.2 };

/** A silk of light: how far it swings, how many bends, where it starts, how fast it is, how wide it is, and its color. */
const SILKS: [swing: number, bends: number, start: number, speed: number, width: number, color: string][] = [
  [0.42, 1.05, 2.5, 0.7, 1.25, "88 92 255"],
  [0.4, 1.2, 0.4, -0.9, 1.1, "0 214 255"],
  [0.3, 0.95, 3.7, 1.2, 0.85, "255 255 255"],
];

function shade(gradient: CanvasGradient, stops: [at: number, color: string][]): CanvasGradient {
  for (const [at, color] of stops) gradient.addColorStop(at, color);
  return gradient;
}

/** One picture. `time` moves the light, `level` (0 to 1) is how loud the voice is. */
export function paint(pen: Pen, scale: number, time: number, level: number): void {
  const R = RADIUS;
  pen.setTransform(scale, 0, 0, scale, (SIZE / 2) * scale, (SIZE / 2) * scale);
  pen.clearRect(-SIZE / 2, -SIZE / 2, SIZE, SIZE);
  const drop = new Path2D();
  drop.arc(0, 0, R, 0, Math.PI * 2);

  // Its shine.
  pen.save();
  pen.shadowColor = `rgb(60 175 255 / ${0.6 + level * 0.4})`;
  pen.shadowBlur = (9 + level * 7) * scale;
  pen.fillStyle = "#8fdcff";
  pen.fill(drop);
  pen.restore();

  pen.save();
  pen.clip(drop);
  // Clear blue in the middle, bright at the edge, as in a drop of water.
  pen.fillStyle = shade(pen.createRadialGradient(0, R * 0.12, 0, 0, 0, R), [[0, "#0f6bea"], [0.45, "#1a8bf6"], [0.72, "#3fb8ff"], [0.9, "#a5e2ff"], [1, "#ecf9ff"]]);
  pen.fillRect(-R, -R, R * 2, R * 2);

  // The voice: silks of light that turn slowly and swing more when it is louder.
  pen.rotate(-0.35 + Math.sin(time * 0.35) * 0.25);
  const steps = 48;
  for (const [swing, bends, start, speed, width, color] of SILKS) {
    const high = R * swing * (0.7 + level * 0.9);
    const edge = (at: number, late: number): number => {
      const calm = Math.cos((at * Math.PI) / 2) ** 1.4;
      return high * calm * Math.sin(at * Math.PI * bends + start + late + time * speed * 1.5);
    };
    const silk = new Path2D();
    for (let step = -steps; step <= steps; step++) silk.lineTo((step / steps) * R, edge(step / steps, 0));
    for (let step = steps; step >= -steps; step--) silk.lineTo((step / steps) * R, edge(step / steps, width));
    silk.closePath();
    pen.fillStyle = shade(pen.createLinearGradient(-R, 0, R, 0), [[0, `rgb(${color} / 0)`], [0.35, `rgb(${color} / 0.8)`], [0.7, `rgb(${color} / 0.55)`], [1, `rgb(${color} / 0)`]]);
    pen.filter = `blur(${0.55 * scale}px)`;
    pen.fill(silk);
  }
  pen.filter = "none";
  pen.restore();

  // The white edge, soft on the inside.
  pen.save();
  pen.clip(drop);
  pen.shadowColor = "#ffffff";
  pen.shadowBlur = 5 * scale;
  pen.strokeStyle = "rgb(255 255 255 / 0.6)";
  pen.lineWidth = 1.8;
  pen.stroke(drop);
  // Light from the upper left, a thin moon.
  pen.filter = `blur(${0.9 * scale}px)`;
  pen.lineCap = "round";
  pen.strokeStyle = "rgb(255 255 255 / 0.9)";
  pen.lineWidth = 2.2;
  pen.beginPath();
  pen.arc(0, 0, R * 0.8, Math.PI * 1.08, Math.PI * 1.42);
  pen.stroke();
  pen.restore();
  pen.strokeStyle = "rgb(255 255 255 / 0.9)";
  pen.lineWidth = 0.8;
  pen.stroke(drop);
}

export class Orb {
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
    const shown = this.canvas.clientWidth || SIZE;
    const scale = Math.max(1, devicePixelRatio) * (shown / SIZE);
    const size = Math.round(SIZE * scale);
    if (this.canvas.width !== size) this.canvas.width = this.canvas.height = size;
    const pen = this.canvas.getContext("2d");
    if (pen) paint(pen, scale, this.time, this.still.matches ? 0 : this.level);
  }
}
