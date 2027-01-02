// The small part of Tauri that these windows use.
interface Tauri {
  core: { invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> };
  event: { listen<T>(event: string, handler: (event: { payload: T }) => void, options: { target: string }): Promise<unknown> };
}
const tauri = (window as unknown as { __TAURI__: Tauri }).__TAURI__;

export const invoke = tauri.core.invoke;

const label = document.body.dataset.window ?? "";

/** Only events for this window. By default Tauri delivers all of them. */
export function listen<T>(event: string, handler: (payload: T) => void): void {
  void tauri.event.listen<T>(event, (e) => handler(e.payload), { target: label });
}

export function find<T extends HTMLElement = HTMLElement>(id: string): T {
  const element = document.getElementById(id);
  if (!element) throw new Error(`missing element: ${id}`);
  return element as T;
}

/** Names come from other apps, so they are only ever set as plain text. */
export function make(tag: string, text = "", className = ""): HTMLElement {
  const element = document.createElement(tag);
  element.textContent = text;
  if (className) element.className = className;
  return element;
}

export const words = (error: unknown): string =>
  typeof error === "string" ? error : "Something went wrong. Try again.";

/** Run a command and say how it went, next to its button. */
export async function attempt(place: string, waiting: string, done: string, job: () => Promise<unknown>): Promise<boolean> {
  const result = find(place);
  result.className = "result";
  result.textContent = waiting;
  try {
    await job();
    result.textContent = done;
    return true;
  } catch (error) {
    result.className = "result bad";
    result.textContent = words(error);
    return false;
  }
}

/** What Hukum is doing now. */
export interface Phase { kind: "idle" | "listening" | "recognizing" | "working" | "speaking"; text: string }

/** A part of a floating window. `light` is the space around it for its shine. */
export interface Place { x: number; y: number; width: number; height: number; corner: number; glass: boolean; light: number }

/**
 * A floating window is larger than what it shows. This tells Windows where
 * the glass is, so that clicks beside it reach the apps behind.
 */
export function float(parts: () => (HTMLElement | Place)[]): { measure: () => void } {
  let last = "";
  let glass: Place[] = [];
  // Clear glass over something dark, darker glass over something bright.
  const adapt = (): void => {
    if (glass.length === 0 || document.hidden) return;
    void invoke<number | null>("behind", { parts: glass }).then((light) => {
      if (light !== null) document.body.dataset.behind = light < 0.22 ? "dark" : light < 0.5 ? "middle" : "bright";
    });
  };
  const measure = (): void => {
    const shapes = parts()
      .filter((part) => !(part instanceof HTMLElement) || part.getClientRects().length > 0)
      .map((part): Place => {
        if (!(part instanceof HTMLElement)) return part;
        const { x, y, width, height } = part.getBoundingClientRect();
        return { x, y, width, height, corner: parseFloat(getComputedStyle(part).borderTopLeftRadius) || 0, glass: true, light: 12 };
      });
    const now = JSON.stringify([shapes, devicePixelRatio]);
    if (now === last) return;
    last = now;
    void invoke("shape", { parts: shapes });
    glass = shapes.filter((shape) => shape.glass);
    adapt();
  };
  const watcher = new ResizeObserver(measure);
  for (const part of parts()) if (part instanceof HTMLElement) watcher.observe(part);
  listen("measure", () => {
    last = "";
    measure();
  });
  window.addEventListener("resize", measure);
  document.addEventListener("visibilitychange", adapt);
  setInterval(adapt, 1500);
  void invoke<boolean>("has_glass").then((glass) => document.body.classList.toggle("solid", !glass));
  return { measure };
}

// Release builds should not offer Reload or Back.
window.addEventListener("contextmenu", (e) => {
  if (!(e.target instanceof HTMLInputElement)) e.preventDefault();
});
