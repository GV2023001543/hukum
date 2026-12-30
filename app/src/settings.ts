import { find, invoke, listen, make, words } from "./common.js";

interface Settings { hotkey: string; private: boolean; has_key: boolean; note: string }
interface Row { id: number; time: number; level: string; actions: string; count: number; result: string }

const privateBox = find<HTMLInputElement>("private");
const hotkey = find<HTMLInputElement>("hotkey");
const key = find<HTMLInputElement>("key");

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
  privateBox.checked = now.private;
  showKey(now.has_key);
  if (now.note === "consent") void askConsent();
  else if (now.note) {
    find("notice").textContent = now.note;
    find("notice").hidden = false;
  }
  await showHistory();
}

function showKey(saved: boolean): void {
  key.placeholder = saved ? "A key is saved" : "Paste your key";
  find<HTMLButtonElement>("key-test").disabled = !saved;
  find<HTMLButtonElement>("key-delete").disabled = !saved;
}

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
async function askConsent(): Promise<void> {
  const text = await invoke<string | null>("set_private", { on: false });
  if (!text) return;
  privateBox.checked = true;
  find("consent-text").textContent = text;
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
  void attempt("private-result", "", "Private Mode is off. Turn it on again at any time.", () => invoke("give_consent"));
});
find("consent-no").addEventListener("click", () => {
  find("consent").hidden = true;
  privateBox.focus();
});
listen<boolean>("private", (on) => (privateBox.checked = on));

// ----- Key -----
find("key-form").addEventListener("submit", (e) => {
  e.preventDefault();
  const value = key.value;
  key.value = "";
  void attempt("key-result", "", "Saved in Windows Credential Manager.", () => invoke("save_key", { key: value })).then(
    (ok) => { if (ok) showKey(true); },
  );
});
find("key-test").addEventListener("click", () =>
  void attempt("key-result", "Testing", "The key works.", () => invoke("test_key")),
);
find("key-delete").addEventListener("click", () =>
  void attempt("key-result", "", "Deleted.", () => invoke("delete_key")).then((ok) => { if (ok) showKey(false); }),
);

// ----- Local AI -----
const checkLocal = (): void =>
  void attempt("local-result", "Checking", "Ready.", () => invoke("local_status"));
find("local-check").addEventListener("click", checkLocal);

// ----- Voice -----
async function showVoice(): Promise<void> {
  const ready = await invoke<boolean>("voice_ready");
  find("voice-get").hidden = ready;
  find("voice-delete").hidden = !ready;
  find("voice-cancel").hidden = true;
}
find("voice-get").addEventListener("click", () => {
  find("voice-get").hidden = true;
  find("voice-cancel").hidden = false;
  void attempt("voice-result", "Downloading", "Voice is ready. Use the microphone button in the command bar.", () =>
    invoke("voice_download"),
  ).then(showVoice);
});
find("voice-cancel").addEventListener("click", () => void invoke("voice_finish"));
find("voice-delete").addEventListener("click", () =>
  void attempt("voice-result", "", "Deleted.", () => invoke("voice_delete")).then(showVoice),
);
listen<number>("download", (percent) => (find("voice-result").textContent = `Downloading, ${percent}%`));

// ----- History -----
async function showHistory(): Promise<void> {
  await attempt("history-result", "", "", async () => {
    const rows = await invoke<Row[]>("history");
    find("history").hidden = rows.length === 0;
    find("history-clear").toggleAttribute("disabled", rows.length === 0);
    find("rows").replaceChildren(...rows.map(line));
  });
  if (find("history").hidden && !find("history-result").textContent)
    find("history-result").textContent = "No tasks yet. Press the hotkey and type one, such as: open notepad";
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

listen("opened", () => {
  void refresh();
  checkLocal();
});
void refresh();
void showVoice();
checkLocal();
