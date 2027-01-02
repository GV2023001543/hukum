// Memory & Learning: what Hukum remembers, and what the user does with it.
import { attempt, find, invoke, make } from "./common.js";

interface Score { own: number; of_own: number; usual: number; of_usual: number }
interface Version { number: number; made: number; base: string; original: Score; adapted: Score }
interface Adapt {
  on: boolean; why_not: string; examples: number; needed: number; folder: string; has_new: boolean; active: number | null; versions: Version[];
}
interface News { time: number; what: string; about: string }
interface Memory {
  on: boolean; learning: boolean; status: string; broken: boolean; usage: { memories: number; bytes: number }; news: News[]; adapt: Adapt;
}
interface Row { id: number; group: string; text: string; edit: string; steps: string | null; about: string; updated: number; waits: boolean }

const GROUPS: [string, string][] = [
  ["facts", "About you"],
  ["names", "Names and words"],
  ["workflows", "Workflows"],
  ["habits", "Habits"],
  ["tasks", "Earlier tasks"],
  ["examples", "Approved for training"],
];
const PLACE = "memory-result";
const search = find<HTMLInputElement>("memory-search");
/** The groups that the user opened. */
const open = new Set<string>();
/** The user writes here now, so the list must not change under the hands. */
let editing = false;

const when = (time: number): string => new Date(time * 1000).toLocaleString([], { dateStyle: "medium", timeStyle: "short" });
const size = (bytes: number): string => (bytes < 1_000_000 ? `${Math.max(1, Math.round(bytes / 1000))} KB` : `${(bytes / 1_000_000).toFixed(1)} MB`);

/** A switch, or the button of a memory: do it and show how things are now. */
async function act(place: string, waiting: string, done: string, job: () => Promise<unknown>): Promise<boolean> {
  const ok = await attempt(place, waiting, done, job);
  await showMemory();
  return ok;
}

export async function showMemory(): Promise<void> {
  const now = await invoke<Memory>("memory");
  find<HTMLInputElement>("memory").checked = now.on;
  const learning = find<HTMLInputElement>("learning");
  learning.checked = now.learning;
  learning.disabled = !now.on;
  const status = find("memory-status");
  status.textContent = now.status;
  status.className = now.broken ? "bad" : "";
  const count = now.usage.memories;
  find("memory-usage").textContent = count === 0 ? "" : `${count} ${count === 1 ? "memory" : "memories"}, ${size(now.usage.bytes)}`;
  find("memory-clear").toggleAttribute("disabled", count === 0 && !now.broken && now.news.length === 0);
  find("memory-find").hidden = count === 0;
  showAdapt(now.adapt);
  await showRows(now.news);
}

let latest = 0;
let shown = "";
let news: News[] = [];
async function showRows(newest = news): Promise<void> {
  news = newest;
  if (editing) return;
  const text = search.value.trim();
  const turn = ++latest;
  const rows = await invoke<Row[]>("memories", { search: text });
  // An older search can be slower than a newer one.
  if (turn !== latest || editing) return;
  // A button must not go away under the mouse for nothing.
  const all = JSON.stringify([rows, news, text]);
  if (all === shown) return;
  shown = all;
  find("suggestions").replaceChildren(...rows.filter((row) => row.waits).map(suggestion));
  const groups = GROUPS.flatMap(([id, title]) => {
    const own = rows.filter((row) => row.group === id);
    return own.length > 0 ? [group(id, title, own.length, own.map(line), text !== "")] : [];
  });
  if (text && groups.length === 0) groups.push(make("p", "Nothing found.", "soft"));
  if (!text && news.length > 0) groups.push(group("news", "Learned lately", null, news.map(newsLine), false));
  find("memories").replaceChildren(...groups);
}

function group(id: string, title: string, count: number | null, rows: HTMLElement[], all: boolean): HTMLElement {
  const details = make("details", "", "service") as HTMLDetailsElement;
  details.open = all || open.has(id);
  const summary = make("summary");
  summary.append(make("b", title));
  if (count !== null) summary.append(make("span", String(count), "soft"));
  // A search opens every group, and that is not a choice of the user.
  summary.addEventListener("click", () => (details.open ? open.delete(id) : open.add(id)));
  const list = make("div");
  list.append(...rows);
  details.append(summary, list);
  return details;
}

function button(text: string, about: string, job: () => void): HTMLElement {
  const element = make("button", text);
  element.setAttribute("aria-label", `${text}: ${about}`);
  element.addEventListener("click", job);
  return element;
}

/** Hukum noticed something. It is only used after a yes. */
function suggestion(row: Row): HTMLElement {
  const box = make("div", "", "consent");
  const buttons = make("div", "", "row");
  const answer = (yes: boolean) => () =>
    void act(PLACE, "", yes ? "Hukum will use it." : "Hukum will not suggest this again.", () => invoke("memory_answer", { id: row.id, yes }));
  buttons.append(button("Remember it", row.text, answer(true)), button("No", row.text, answer(false)));
  box.append(make("p", `Should Hukum remember this? ${row.text}`), buttons);
  return box;
}

function line(row: Row): HTMLElement {
  const element = make("div", "", "key");
  const remove = row.group === "habits" ? "Reset" : "Delete";
  element.append(make("b", row.text));
  if (row.edit) element.append(button("Edit", row.text, () => element.replaceWith(editor(row))));
  element.append(
    button(remove, row.text, () => void act(PLACE, "", "", () => invoke("memory_delete", { id: row.id }))),
    make("p", `${row.about}. ${when(row.updated)}`, "soft"),
  );
  return element;
}

function field(label: string, value: string): [HTMLElement, HTMLInputElement] {
  const box = make("label", `${label} `, "field");
  const input = make("input") as HTMLInputElement;
  input.value = value;
  input.maxLength = 500;
  box.append(input);
  return [box, input];
}

function editor(row: Row): HTMLElement {
  editing = true;
  const form = make("form", "", "key edit") as HTMLFormElement;
  const [box, text] = field(row.steps === null ? "Memory" : "Name", row.edit);
  const [stepsBox, steps] = field("Steps, with commas", row.steps ?? "");
  const save = make("button", "Save", "main");
  const cancel = make("button", "Cancel") as HTMLButtonElement;
  cancel.type = "button";
  const close = (): void => {
    editing = false;
    shown = "";
    void showMemory();
  };
  cancel.addEventListener("click", close);
  form.addEventListener("keydown", (e) => {
    if (e.key === "Escape") close();
  });
  form.addEventListener("submit", (e) => {
    e.preventDefault();
    const change = { id: row.id, text: text.value, steps: row.steps === null ? null : steps.value };
    void attempt(PLACE, "", "Memory updated.", () => invoke("memory_edit", change)).then((ok) => {
      if (ok) close();
      else find(PLACE).scrollIntoView({ block: "nearest" });
    });
  });
  const buttons = make("div", "", "row");
  buttons.append(save, cancel);
  form.append(box, ...(row.steps === null ? [] : [stepsBox]), buttons);
  requestAnimationFrame(() => text.focus());
  return form;
}

function newsLine(item: News): HTMLElement {
  const element = make("div", "", "key");
  element.append(make("b", item.about ? `${item.what}: ${item.about}` : item.what), make("span", when(item.time), "soft"));
  return element;
}

// ----- Model adaptation -----

const ADAPT = "adapt-result";
let comparing = false;
function showAdapt(now: Adapt): void {
  const box = find<HTMLInputElement>("adapt-on");
  box.checked = now.on;
  box.disabled = now.why_not !== "" && !now.on;
  const ready = now.on && !now.why_not;
  find("adapt-text").textContent = now.why_not
    ? `Model adaptation unavailable: ${now.why_not}`
    : now.on
      ? `${now.examples} of at least ${now.needed} approved tasks. Hukum never trains by itself: it writes a file for the training program into ${now.folder}.`
      : "Off. Nothing is collected.";
  find("adapt-buttons").hidden = !ready;
  find("adapt-prepare").toggleAttribute("disabled", now.examples < now.needed);
  find("adapt-try").toggleAttribute("disabled", !now.has_new || comparing);
  const versions = now.versions.map((one) => version(`Version ${one.number}, ${when(one.made)}`, score(one), one.number, now.active));
  if (versions.length > 0) versions.unshift(version("Original model", "", null, now.active));
  find("adapt-versions").replaceChildren(...versions);
}
const score = ({ original, adapted }: Version): string =>
  `Your tasks: ${adapted.own} of ${adapted.of_own} right, before ${original.own}. Usual tasks: ${adapted.usual} of ${adapted.of_usual}, before ${original.usual}.`;

function version(name: string, about: string, number: number | null, active: number | null): HTMLElement {
  const element = make("div", "", number === active ? "key good" : "key");
  element.append(make("b", name));
  if (number === active) element.append(make("span", "In use", "state"));
  else element.append(button("Use", name, () => void act(ADAPT, "One moment…", "Changed.", () => invoke("adapt_use", { number }))));
  if (about) element.append(make("p", about, "soft"));
  return element;
}
find("adapt-prepare").addEventListener("click", () => {
  let path = "";
  const write = async (): Promise<void> => void (path = await invoke<string>("adapt_prepare"));
  void attempt(ADAPT, "", "", write).then((ok) => {
    if (ok) find(ADAPT).textContent = `Written: ${path}`;
  });
});
find("adapt-try").addEventListener("click", () => {
  if (comparing) return;
  comparing = true;
  find("adapt-try").setAttribute("disabled", "");
  void act(ADAPT, "Comparing. This takes some minutes, and the AI on this PC rests meanwhile.", "The new version is better, so it is used now.", () =>
    invoke("adapt_try"),
  ).finally(() => {
    comparing = false;
    void showMemory().catch(() => undefined);
  });
});

// ----- Switches, search and "Delete all" -----

const switches: [string, string, string][] = [
  ["memory", "memory", PLACE],
  ["learning", "learning", PLACE],
  ["adapt-on", "adapt", ADAPT],
];
for (const [id, what, place] of switches) {
  const box = find<HTMLInputElement>(id);
  box.addEventListener("change", () => void act(place, "", "", () => invoke("set_memory", { what, on: box.checked })));
}
search.addEventListener("input", () => void showRows());
const sure = (ask: boolean): void => {
  find("memory-sure").hidden = !ask;
  find(ask ? "memory-sure-no" : "memory-clear").focus();
};
find("memory-clear").addEventListener("click", () => sure(true));
find("memory-sure-no").addEventListener("click", () => sure(false));
find("memory-sure-yes").addEventListener("click", () => {
  sure(false);
  editing = false;
  shown = "";
  search.value = "";
  void act(PLACE, "", "Everything is deleted.", () => invoke("memory_clear"));
});
// Hukum also learns while this window is open.
setInterval(() => {
  if (!document.hidden) void showMemory().catch(() => undefined);
}, 4000);
