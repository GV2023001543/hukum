import { find, invoke, listen, make } from "./common.js";

export interface Model { id: number; size: number; received: number; ready: boolean; busy: boolean; checking: boolean; problem: string }

const ABOUT: [name: string, text: string][] = [
  ["AI on this PC", "Understands what you want and answers simple questions. It works without internet."],
  ["Voice", "Turns your speech into text."],
];
const mb = (bytes: number): string =>
  bytes >= 1e9 ? `${(bytes / 1e9).toFixed(2)} GB` : `${Math.round(bytes / 1e6)} MB`;

function state(model: Model): string {
  if (model.checking) return "Checking the file";
  if (model.busy) return `${mb(model.received)} of ${mb(model.size)}`;
  if (model.ready) return "Ready";
  return model.received > 0 ? `${mb(model.received)} of ${mb(model.size)} is here` : mb(model.size);
}

/** Both files with their progress, and with buttons if `full`. */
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
  line.append(make("b", name), make("span", state(model), "soft state"));
  box.append(line, make("p", about, "soft"));
  if (!model.ready || model.busy) {
    const progress = make("progress") as HTMLProgressElement;
    progress.max = model.size;
    progress.value = model.received;
    progress.setAttribute("aria-label", name);
    box.append(progress);
  }
  if (model.problem) box.append(make("p", model.problem, "bad"));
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
