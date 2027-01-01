import { find, invoke, listen, make } from "./common.js";

export interface Model {
  id: number; part: string; title: string; drive: string; free: number; needs: number; size: number; received: number; ready: boolean; busy: boolean; checking: boolean; problem: string;
}
/** The program that runs the file. */
export interface Local {
  text: string; ready: boolean; title: string; sees: boolean; memory: number; on_graphics_card: boolean; restarts: number; problem: boolean;
  sight: { text: string; ready: boolean; title: string; memory: number; on_graphics_card: boolean; restarts: number } | null;
}

const ABOUT: Record<string, [name: string, text: string]> = {
  ai: ["AI on this PC", "Understands you and answers simple questions, also without internet."],
  ears: ["Its ears", "Let it understand more of what you say."],
  eyes: ["Its eyes", "Look at the screen and decide where to click and what to type."],
};
/** What the last real test of a part said. */
interface Part { part: string; state: "off" | "starting" | "testing" | "works" | "broken"; text: string; at: number; milliseconds: number }
const STATES = { off: "Not running", starting: "Starting", testing: "Testing", works: "Works", broken: "Does not work" };
let parts: Part[] = [];

const mb = (bytes: number): string =>
  bytes >= 1e10 ? `${Math.round(bytes / 1e9)} GB` : bytes >= 1e9 ? `${(bytes / 1e9).toFixed(2)} GB` : `${Math.round(bytes / 1e6)} MB`;

function state(model: Model): string {
  if (model.checking) return "Checking the file";
  if (model.busy) return `${mb(model.received)} of ${mb(model.size)}`;
  // That the file is here does not mean that it works.
  if (model.ready) return STATES[part(model)?.state ?? "starting"];
  return model.received > 0 ? `${mb(model.received)} of ${mb(model.size)} is here` : mb(model.size);
}

const part = (model: Model): Part | undefined => parts.find((one) => one.part === model.part);

/** The proof, or what is wrong. */
function proof(model: Model): HTMLElement | undefined {
  const found = part(model);
  if (!model.ready || model.busy || !found) return undefined;
  if (found.state === "works") {
    const time = new Date(found.at * 1000).toLocaleTimeString([], { timeStyle: "short" });
    return make("p", `Tested at ${time}: it answered in ${(found.milliseconds / 1000).toFixed(1)} seconds.`, "soft");
  }
  return found.text ? make("p", found.text, found.state === "broken" ? "bad" : "soft") : undefined;
}

/** How much room it takes, before and after. */
function space(model: Model): string {
  const drive = model.drive.replace(":", "");
  if (model.ready) return `Uses ${mb(model.size)} on drive ${drive}. ${mb(model.free)} is free.`;
  if (model.needs > model.free) {
    return `Needs ${mb(model.needs)} of free space on drive ${drive}, but only ${mb(model.free)} is free. Make room, then the download goes on by itself.`;
  }
  return `Needs ${mb(model.size)} on drive ${drive}. ${mb(model.free)} is free.`;
}

/** The files with their progress and their buttons. */
export function showModels(place: string): void {
  let last: Model[] = [];
  const show = (models: Model[]): void => {
    last = models;
    find(place).replaceChildren(...models.map((model) => one(model)));
  };
  listen<Model[]>("models", show);
  void invoke<Model[]>("models_state").then(show);
  const look = async (): Promise<void> => {
    if (document.hidden) return;
    const now = await invoke<Part[]>("local_parts");
    if (JSON.stringify(now) === JSON.stringify(parts)) return;
    parts = now;
    show(last);
  };
  void look();
  setInterval(() => void look(), 1000);
}

function one(model: Model): HTMLElement {
  const [name, about] = ABOUT[model.part] ?? ["", ""];
  const box = make("div", "", model.ready && part(model)?.state === "works" ? "model ready" : "model");
  const line = make("div", "", "line");
  line.append(make("b", `${name} (${model.title})`), make("span", state(model), "soft state"));
  box.append(line, make("p", about, "soft"));
  const tight = !model.ready && model.needs > model.free;
  box.append(make("p", space(model), tight ? "bad" : "soft"));
  const tested = proof(model);
  if (tested) box.append(tested);
  if (!model.ready || model.busy) {
    const progress = make("progress") as HTMLProgressElement;
    progress.max = model.size;
    progress.value = model.received;
    progress.setAttribute("aria-label", name);
    box.append(progress);
  }
  if (model.problem && model.needs <= model.free) box.append(make("p", model.problem, "bad"));
  box.append(buttons(model));
  return box;
}

function buttons(model: Model): HTMLElement {
  const row = make("div", "", "row");
  const add = (text: string, command: string): void => {
    const button = make("button", text);
    button.addEventListener("click", () => void invoke(command, { id: model.id }));
    row.append(button);
  };
  if (model.busy) {
    if (!model.checking) add("Cancel", "model_cancel");
  } else if (model.ready) {
    add("Check and repair", "model_repair");
    add("Delete", "model_delete");
  } else add(model.received > 0 ? "Continue the download" : "Download", "model_get");
  return row;
}
