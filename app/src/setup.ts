import { find, invoke, words } from "./common.js";
import { Flower } from "./flower.js";
import { showModels, type Model } from "./models.js";

interface Settings { wake: boolean; speak: boolean }

const get = find<HTMLButtonElement>("get");
const later = find<HTMLButtonElement>("later");
const flower = new Flower(find<HTMLCanvasElement>("picture"));
let models: Model[] = [];

const left = (): Model[] => models.filter((model) => !model.ready);
const busy = (): boolean => models.some((model) => model.busy);
const done = (): boolean => models.length > 0 && left().length === 0 && !busy();

showModels("models", false, (now) => {
  models = now;
  flower.set(busy() ? "working" : "idle");
  find("title").textContent = done() ? "Hukum is ready" : busy() ? "Hukum is getting its AI" : "Hukum needs one file, once";
  find("about").textContent = done()
    ? "Say “Hukum” and then what you want, such as: Hukum, open Notepad."
    : "It stays on this PC and comes from huggingface.co. The download sends nothing about you.";
  find("hint").textContent = busy()
    ? "You can close this window. The download goes on, also after a restart."
    : left().some((model) => model.problem) ? "Hukum tries again by itself." : "";
  get.textContent = done() ? "Start" : busy() ? "Cancel" : left().some((m) => m.received > 0) ? "Continue" : "Download";
  get.classList.toggle("main", !busy());
  later.hidden = done() || busy();
});

async function close(): Promise<void> {
  try {
    await invoke("setup_seen");
  } catch (error) {
    find("hint").textContent = words(error);
    return;
  }
  window.close();
}
get.addEventListener("click", () => {
  if (done()) return void close();
  const command = busy() ? "model_cancel" : "model_get";
  for (const model of busy() ? models : left()) void invoke(command, { id: model.id });
});
later.addEventListener("click", () => void close());

for (const name of ["wake", "speak"] as const) {
  const box = find<HTMLInputElement>(name);
  box.addEventListener("change", () => {
    invoke(`set_${name}`, { on: box.checked }).catch((error: unknown) => {
      box.checked = !box.checked;
      find("hint").textContent = words(error);
    });
  });
}
void invoke<Settings>("settings").then((now) => {
  find<HTMLInputElement>("wake").checked = now.wake;
  find<HTMLInputElement>("speak").checked = now.speak;
});
