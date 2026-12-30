import { find, float, invoke, listen, words, type Phase } from "./common.js";

interface Overview {
  private: boolean; wake: boolean; mic_problem: string; mic_denied: boolean;
  local: "off" | "missing" | "starting" | "ready" | "memory" | "damaged" | "failed";
  has_speech: boolean; hotkey: string; stage: "full" | "small" | "hidden";
}

const LOCAL: Record<Overview["local"], [dot: string, text: string]> = {
  ready: ["", "The AI on this PC is ready"],
  starting: ["wait", "The AI on this PC is starting"],
  missing: ["look", "The AI on this PC is not set up yet"],
  memory: ["look", "Too little free memory for the AI on this PC. It starts by itself when there is more"],
  damaged: ["look", "The AI file is damaged. Repair it in Settings"],
  failed: ["look", "The AI on this PC did not start. See Settings"],
  off: ["look", "The AI on this PC is off"],
};

const menu = find("menu");
const chevron = find("chevron");
const wake = find<HTMLInputElement>("wake");
const privateBox = find<HTMLInputElement>("private");
const orb = find("orb");
let small = false;
let timer = 0;

async function refresh(): Promise<void> {
  const now = await invoke<Overview>("overview");
  const [dot, text] = LOCAL[now.local];
  find("local-dot").className = `dot ${dot}`;
  find("local").textContent = text;
  const missing = now.local === "missing" || !now.has_speech;
  if (now.local !== "missing" && !now.has_speech) {
    find("local-dot").className = "dot look";
    find("local").textContent = "Voice is not set up yet";
  }
  find("local-get").hidden = !missing;
  wake.checked = now.wake;
  privateBox.checked = now.private;
  find("mic-line").hidden = !now.mic_problem;
  find("mic-why").textContent = now.mic_problem;
  find("mic-fix").hidden = !now.mic_denied;
  find("mic-off").hidden = !now.mic_problem;
  setStage(now.stage);
}

function setStage(stage: Overview["stage"]): void {
  small = stage === "small";
  document.body.classList.toggle("small", small);
  const what = small ? "Open Hukum" : "Write to Hukum";
  orb.title = what;
  orb.setAttribute("aria-label", what);
  if (small) open(false);
}

function open(on: boolean): void {
  menu.hidden = !on;
  chevron.setAttribute("aria-expanded", String(on));
  clearInterval(timer);
  // The state of the local AI can change while the menu is open.
  if (on) timer = setInterval(() => void refresh(), 1000);
}

async function attempt(command: string, box: HTMLInputElement): Promise<void> {
  try {
    const consent = await invoke<string | null>(command, { on: box.checked });
    if (consent) {
      box.checked = true;
      void invoke("open_settings", { consent: true });
    }
  } catch (error) {
    box.checked = !box.checked;
    find("local").textContent = words(error);
  }
}

chevron.addEventListener("click", () => {
  const on = Boolean(menu.hidden);
  void refresh().then(() => open(on));
});
orb.addEventListener("click", () => void invoke("set_stage", { stage: "full" }));
find("minimize").addEventListener("click", () => void invoke("set_stage", { stage: "small" }));
find("close").addEventListener("click", () => {
  open(false);
  void invoke("set_stage", { stage: "hidden" });
});
find("expand").addEventListener("click", () => void invoke("expand"));
find("mic-off").addEventListener("click", () => chevron.click());
find("mic-fix").addEventListener("click", () => void invoke("open_mic_settings"));
find("local-get").addEventListener("click", () => void invoke("open_setup"));
find("settings").addEventListener("click", () => {
  open(false);
  void invoke("open_settings");
});
find("quit").addEventListener("click", () => void invoke("quit"));
wake.addEventListener("change", () => void attempt("set_wake", wake));
privateBox.addEventListener("change", () => void attempt("set_private", privateBox));
window.addEventListener("keydown", (e) => {
  if (e.key === "Escape") open(false);
});
window.addEventListener("blur", () => open(false));

listen<Phase>("phase", ({ kind }) => {
  document.body.dataset.phase = kind;
  if (kind !== "listening") orb.style.setProperty("--level", "0");
});
listen<number>("level", (level) => orb.style.setProperty("--level", level.toFixed(2)));
listen<Overview["stage"]>("stage", setStage);
listen("changed", () => void refresh());
float(() => [find("pill"), menu]);
void refresh();
