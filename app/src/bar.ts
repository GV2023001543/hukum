import { find, invoke, listen, make, words } from "./common.js";

interface Choice { number: number; name: string; kind: string; enabled: boolean }
interface Result { state: string; message: string; choices: Choice[] }
interface BarState { target: string; private: boolean; busy: boolean }

const input = find<HTMLInputElement>("text");
const privateBox = find<HTMLInputElement>("private");
const say = find("say");
const list = find("list");
const sending = find("sending");

function tell(state: string, message: string, bad = false): void {
  const start = make("b", state, bad ? "bad" : "");
  say.replaceChildren(start, message ? ` ${message}` : "");
}

function working(on: boolean): void {
  clearTimeout(hiding);
  find("form").hidden = on;
  find("working").hidden = !on;
  // The small window has no room for these while a task runs.
  find("private-label").hidden = on;
  find("settings").hidden = on;
  sending.toggleAttribute("hidden", true);
  if (on) {
    list.hidden = true;
    find("now").textContent = "Working";
    say.textContent = "Press Esc to stop.";
  }
}

async function start(command: string, args: Record<string, unknown>): Promise<void> {
  working(true);
  try {
    await invoke(command, args);
  } catch (error) {
    working(false);
    tell("", words(error));
  }
}

/** A finished task needs no answer. Anything else stays until it is read. */
let hiding = 0;
function hideLater(): void {
  clearTimeout(hiding);
  hiding = setTimeout(() => {
    if (document.hasFocus() || document.body.matches(":hover")) hideLater();
    else void invoke("hide_bar");
  }, 5000);
}

async function refresh(): Promise<void> {
  const state = await invoke<BarState>("bar_state");
  privateBox.checked = state.private;
  if (state.busy) return;
  working(false);
  list.hidden = true;
  say.textContent = state.target ? `Works in: ${state.target}` : "No window is chosen. You can still open apps.";
  input.focus();
  input.select();
}

find("form").addEventListener("submit", (e) => {
  e.preventDefault();
  void start("run", { text: input.value });
});
const mic = find<HTMLButtonElement>("mic");
mic.addEventListener("click", async () => {
  if (mic.classList.contains("on")) return void invoke("voice_finish");
  if (!(await invoke<boolean>("voice_ready"))) {
    return tell("", "Voice needs a one-time download. Open Settings and look for Voice.");
  }
  tell("", "Starting the microphone");
  try {
    input.value = await invoke<string>("listen");
    tell("", "Check the text, then press Enter.");
  } catch (error) {
    tell("", words(error));
  }
  input.focus();
});
listen<boolean>("listening", (on) => {
  mic.classList.toggle("on", on);
  mic.setAttribute("aria-label", on ? "Finish speaking" : "Speak a command");
  tell("", on ? "Listening. Speak, then pause." : "Recognizing");
});
find("stop").addEventListener("click", () => void invoke("stop"));
find("settings").addEventListener("click", () => {
  void invoke("open_settings");
  void invoke("hide_bar");
});
privateBox.addEventListener("change", async () => {
  const on = privateBox.checked;
  try {
    const consent = await invoke<string | null>("set_private", { on });
    if (consent) {
      privateBox.checked = true;
      tell("", "Read what may be sent first: open Settings, Private Mode.");
    }
  } catch (error) {
    privateBox.checked = !on;
    tell("", words(error));
  }
});
window.addEventListener("keydown", (e) => {
  if (e.key === "Escape") void invoke("hide_bar");
});

listen("opened", () => void refresh());
listen<boolean>("private", (on) => (privateBox.checked = on));
listen<{ kind: string; text: string }>("status", ({ kind, text }) => {
  sending.toggleAttribute("hidden", kind !== "sending");
  if (kind === "sending") find("now").textContent = "Asking the cloud AI";
  else if (text) find("now").textContent = text;
});
listen<Result>("result", (result) => {
  working(false);
  tell(result.state, result.message, ["Failed", "Not allowed"].includes(result.state));
  if (result.state === "Done") input.value = "";
  list.replaceChildren(
    ...result.choices.map((choice) => {
      const button = make("button") as HTMLButtonElement;
      button.append(
        make("span", String(choice.number), "number"),
        make("span", choice.name || "(no name)", "name"),
        make("span", choice.kind, "soft"),
      );
      button.disabled = !choice.enabled;
      button.addEventListener("click", () => void start("pick", { number: choice.number }));
      const item = make("li");
      item.append(button);
      return item;
    }),
  );
  list.hidden = result.choices.length === 0;
  if (result.state === "Done") hideLater();
});
void refresh();
