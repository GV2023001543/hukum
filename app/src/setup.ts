import { find, invoke, words } from "./common.js";
import { Orb } from "./orb.js";
import { showModels, type Local, type Model } from "./models.js";

interface Settings { wake: boolean; speak: boolean; languages: string[] }

const get = find<HTMLButtonElement>("get");
const later = find<HTMLButtonElement>("later");
const orb = new Orb(find<HTMLCanvasElement>("picture"));
let models: Model[] = [];
let local: Local | undefined;

const left = (): Model[] => models.filter((model) => !model.ready);
const busy = (): boolean => models.some((model) => model.busy);
const done = (): boolean => models.length > 0 && left().length === 0 && !busy();

/** Hukum works with the first file. The second one gives it eyes. */
const works = (): boolean => models[0]?.ready === true;

function shown(): void {
  orb.set(busy() ? "working" : "idle");
  find("title").textContent = done() ? (local?.ready ? "Hukum is ready" : local?.problem ? "The AI did not start" : "Almost ready") : works() ? "Hukum works already" : busy() ? "Hukum is getting its AI" : "Hukum needs two files, once";
  find("about").textContent = done() && !local?.ready
    ? local?.text ?? "The AI starts now. That takes a few seconds."
    : done()
    ? "Say “Hukum” and then what you want, such as: Hukum, open Notepad."
    : works()
    ? "Say “Hukum” and then what you want. With the second file it can also see the screen."
    : "They stay on this PC and come from huggingface.co. The download sends nothing about you.";
  find("hint").textContent = busy()
    ? "You can close this window. The download goes on, also after a restart."
    : left().some((model) => model.problem) ? "Hukum tries again by itself." : "";
  get.textContent = done() ? (local?.problem ? "Start it again" : "Start") : busy() ? "Cancel" : left().some((m) => m.received > 0) ? "Continue" : "Download";
  get.classList.toggle("main", !busy());
  later.hidden = (done() && !local?.problem) || busy();
}
showModels("models", false, (now) => {
  models = now;
  shown();
});
setInterval(() => {
  if (!done() || document.hidden) return;
  void invoke<Local>("local_status").then((now) => {
    local = now;
    shown();
  });
}, 1000);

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
  if (done() && local?.problem) return void invoke("local_retry");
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
  const more = ["Telugu", "Hindi"].filter((name) => now.languages.includes(name.toLowerCase()));
  find("spoken").textContent = more.length === 0
    ? "You can speak English. Telugu and Hindi are in the settings."
    : `You can speak English${more.length > 1 ? "," : " or"} ${more.join(" or ")}.`;
});
