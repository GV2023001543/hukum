import { find, invoke, listen, make } from "./common.js";

export interface Model {
  id: number; title: string; drive: string; free: number; needs: number; size: number; received: number; ready: boolean; busy: boolean; checking: boolean; problem: string;
}
/** The program that runs the file. */
export interface Local {
  text: string; ready: boolean; title: string; sees: boolean; memory: number; on_graphics_card: boolean; restarts: number; problem: boolean;
}

const ABOUT: [name: string, text: string][] = [
  ["AI on this PC", "Understands you and answers simple questions, also without internet."],
  ["Its eyes", "Let it see what is on the screen, also in apps that do not say what they show."],
];
const mb = (bytes: number): string =>
  bytes >= 1e10 ? `${Math.round(bytes / 1e9)} GB` : bytes >= 1e9 ? `${(bytes / 1e9).toFixed(2)} GB` : `${Math.round(bytes / 1e6)} MB`;

function state(model: Model): string {
  if (model.checking) return "Checking the file";
  if (model.busy) return `${mb(model.received)} of ${mb(model.size)}`;
  if (model.ready) return "Ready";
  return model.received > 0 ? `${mb(model.received)} of ${mb(model.size)} is here` : mb(model.size);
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

/** The files with their progress, and with buttons if `full`. */
export function showModels(place: string, full: boolean, changed: (models: Model[]) => void): void {
  const show = (models: Model[]): void => {
    find(place).replaceChildren(...models.map((model) => one(model, full)));
    changed(models);
  };
  listen<Model[]>("models", show);
  void invoke<Model[]>("models_state").then(show);
}

function one(model: Model, full: boolean): HTMLElement {
  const [name, about] = ABOUT[model.id] ?? ["", ""];
  const box = make("div", "", model.ready ? "model ready" : "model");
  const line = make("div", "", "line");
  line.append(make("b", `${name} (${model.title})`), make("span", state(model), "soft state"));
  box.append(line, make("p", about, "soft"), make("p", space(model), model.needs > model.free ? "bad" : "soft"));
  if (!model.ready || model.busy) {
    const progress = make("progress") as HTMLProgressElement;
    progress.max = model.size;
    progress.value = model.received;
    progress.setAttribute("aria-label", name);
    box.append(progress);
  }
  if (model.problem && model.needs <= model.free) box.append(make("p", model.problem, "bad"));
  if (full) box.append(buttons(model));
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
