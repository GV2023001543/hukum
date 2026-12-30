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

// Release builds should not offer Reload or Back.
window.addEventListener("contextmenu", (e) => {
  if (!(e.target instanceof HTMLInputElement)) e.preventDefault();
});
