import { find, invoke, listen, make, words } from "./common.js";
import { showModels, type Local } from "./models.js";
import { openService, showServices } from "./services.js";

interface Settings {
  hotkey: string; private: boolean; never_ask: boolean; look: boolean; wake: boolean; speak: boolean; mic_problem: string; note: string;
}
interface Row { id: number; time: number; level: string; actions: string; count: number; result: string }

const privateBox = find<HTMLInputElement>("private");
const neverAsk = find<HTMLInputElement>("never-ask");
const look = find<HTMLInputElement>("look");
const hotkey = find<HTMLInputElement>("hotkey");

/** Run a command and say how it went, next to its button. */
async function attempt(place: string, waiting: string, done: string, job: () => Promise<unknown>): Promise<boolean> {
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

async function refresh(): Promise<void> {
  const now = await invoke<Settings>("settings");
  hotkey.value = now.hotkey;
  showNow(now);
  await Promise.all([showServices(), showHistory()]);
}

/** Reading the settings also takes the note, so it must be shown each time. */
function showNow(now: Settings): void {
  privateBox.checked = now.private;
  neverAsk.checked = now.never_ask;
  look.checked = now.look;
  find<HTMLInputElement>("wake").checked = now.wake;
  find<HTMLInputElement>("speak").checked = now.speak;
  find("mic-line").hidden = !now.mic_problem;
  find("mic-why").textContent = now.mic_problem;
  if (now.note === "consent") void askConsent();
  else if (now.note === "keys") void showServices().then(() => openService("holo"));
  else if (now.note) {
    find("notice-text").textContent = now.note;
    find("notice").hidden = false;
  }
}
find("notice-close").addEventListener("click", () => (find("notice").hidden = true));

// ----- Hotkey -----
const NAMES: Record<string, string> = { Control: "", Alt: "", Shift: "", Meta: "" };
hotkey.addEventListener("keydown", (e) => {
  if (e.key === "Tab") return;
  e.preventDefault();
  if (e.key in NAMES) return;
  const parts = [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", e.metaKey && "Super"].filter(Boolean);
  hotkey.value = [...parts, e.code.replace(/^(Key|Digit)/, "")].join("+");
});
find("hotkey-save").addEventListener("click", () =>
  void attempt("hotkey-result", "", "Saved.", () => invoke("set_hotkey", { hotkey: hotkey.value })).then((ok) => {
    if (ok) find("notice").hidden = true;
  }),
);

// ----- Private Mode -----
let consentFor = "";
async function askConsent(): Promise<void> {
  const ask = await invoke<{ id: string; text: string } | null>("set_private", { on: false });
  if (!ask) return;
  consentFor = ask.id;
  privateBox.checked = true;
  find("consent-text").textContent = ask.text;
  find("consent").hidden = false;
  find("private-section").scrollIntoView();
  find("consent-no").focus();
}
privateBox.addEventListener("change", () => {
  const on = privateBox.checked;
  find("consent").hidden = true;
  void attempt("private-result", "", "", () => (on ? invoke("set_private", { on }) : askConsent())).then((ok) => {
    if (!ok) privateBox.checked = !on;
  });
});
find("consent-yes").addEventListener("click", () => {
  find("consent").hidden = true;
  void attempt("private-result", "", "Private Mode is off. Turn it on again at any time.", () => invoke("give_consent", { id: consentFor }));
});
find("consent-no").addEventListener("click", () => {
  find("consent").hidden = true;
  privateBox.focus();
});
listen("changed", () => {
  void invoke<Settings>("settings").then(showNow);
  void showServices();
});

// ----- Permissions -----
neverAsk.addEventListener("change", () => {
  const on = neverAsk.checked;
  const done = on ? "Hukum only asks before it sends or deletes something." : "Hukum asks before risky steps.";
  void attempt("never-ask-result", "", done, () => invoke("set_never_ask", { on })).then((ok) => {
    if (!ok) neverAsk.checked = !on;
  });
});

// ----- Screen -----
look.addEventListener("change", () => {
  const on = look.checked;
  const done = on ? "Hukum looks when it has to." : "Hukum takes no pictures. In some apps it cannot help then.";
  void attempt("look-result", "", done, () => invoke("set_look", { on })).then((ok) => {
    if (!ok) look.checked = !on;
  });
});

// ----- Voice and the local AI -----
for (const name of ["wake", "speak"] as const) {
  const box = find<HTMLInputElement>(name);
  box.addEventListener("change", () => {
    const on = box.checked;
    void attempt("voice-result", "", "", () => invoke(`set_${name}`, { on })).then((ok) => {
      if (!ok) box.checked = !on;
    });
  });
}
find("mic-fix").addEventListener("click", () => void invoke("open_mic_settings"));
showModels("models");
async function showLocal(): Promise<void> {
  if (document.hidden) return;
  const local = await invoke<Local>("local_status");
  const where = (on: boolean): string => (on ? "the graphics card" : "the processor");
  const again = (times: number): string => (times > 0 ? ` It was started again ${times} times after a crash.` : "");
  const { sight } = local;
  const sees = local.sees ? " It can see the screen." : sight ? "" : " It cannot see the screen yet.";
  const looks = !sight
    ? ""
    : sight.ready
      ? ` ${sight.title} looks at the screen and decides where to click. It runs on ${where(sight.on_graphics_card)} and uses ${sight.memory} MB.${again(sight.restarts)}`
      : ` For the screen: ${sight.text}`;
  find("local-result").textContent = local.ready
    ? `${local.text} ${local.title} runs on ${where(local.on_graphics_card)} and uses ${local.memory} MB of memory.${sees}${again(local.restarts)}${looks}`
    : local.text;
  find("local-again").hidden = !local.problem;
}
find("local-test").addEventListener("click", () => void invoke("test_parts"));
find("local-again").addEventListener("click", () => void invoke("local_retry").then(showLocal));
setInterval(() => void showLocal(), 2000);

// ----- History -----
async function showHistory(): Promise<void> {
  await attempt("history-result", "", "", async () => {
    const rows = await invoke<Row[]>("history");
    find("history").hidden = rows.length === 0;
    find("history-clear").toggleAttribute("disabled", rows.length === 0);
    find("rows").replaceChildren(...rows.map(line));
  });
  if (find("history").hidden && !find("history-result").textContent)
    find("history-result").textContent = "No tasks yet. Say “Hukum, open Notepad”, for example.";
}
function line(row: Row): HTMLElement {
  const time = new Date(row.time * 1000).toLocaleString([], { dateStyle: "medium", timeStyle: "short" });
  const remove = make("button", "Delete");
  remove.setAttribute("aria-label", `Delete the entry from ${time}`);
  remove.addEventListener("click", () => {
    void attempt("history-result", "", "", () => invoke("history_delete", { id: row.id })).then((ok) => (ok ? showHistory() : undefined));
  });
  const last = make("td");
  last.append(remove);
  const actions = make("td", String(row.count));
  actions.title = row.actions;
  const element = make("tr");
  element.append(make("td", time), make("td", row.level), actions, make("td", row.result), last);
  return element;
}
find("history-clear").addEventListener("click", () => {
  void attempt("history-result", "", "", () => invoke("history_clear")).then((ok) => (ok ? showHistory() : undefined));
});

listen("opened", () => void refresh());
void refresh();
void showLocal();
