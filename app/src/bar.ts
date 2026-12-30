import { find, float, invoke, listen, make, words, type Phase } from "./common.js";
import { rich } from "./rich.js";

interface Choice { number: number; name: string; kind: string; enabled: boolean }
interface Result { state: string; message: string; choices: Choice[]; level: string }
interface Target { name: string; title: string; ok: boolean }
interface BarState { target: Target | null; busy: boolean; hears: boolean }

const shell = find("shell");
const input = find<HTMLInputElement>("text");
const go = find<HTMLButtonElement>("go");
const mic = find("mic");
const step = find("step");
const sending = find("sending");
const wave = find("wave");
const list = find("list");
const scroll = find("scroll");
const BARS = 30;
const KEPT = 20;

let phase: Phase["kind"] = "idle";
let turn: HTMLElement | null = null;
let large = false;

// ----- The conversation above the line. It is never saved. -----

function open(on: boolean): void {
  shell.classList.toggle("open", on);
  find("inside").inert = !on;
  if (!on) {
    large = false;
    showSize();
    list.hidden = true;
  }
}

/** Large shows the whole conversation, small only the last turn. */
function showSize(): void {
  shell.classList.toggle("large", large);
  find("clear").hidden = !large;
  const turns = [...scroll.children] as HTMLElement[];
  turns.forEach((one, at) => (one.hidden = !large && at < turns.length - 1));
  scroll.scrollTop = scroll.scrollHeight;
}

function newTurn(you: string): void {
  scroll.querySelector(".empty")?.remove();
  turn = make("article", "", "turn");
  turn.append(make("p", you, "you"));
  scroll.append(turn);
  while (scroll.children.length > KEPT) scroll.firstElementChild?.remove();
  list.hidden = true;
  showSize();
  if (!large) open(false);
}

function reply(state: string, message: string, note = ""): void {
  if (!turn) newTurn("");
  turn?.querySelectorAll(".reply, .note").forEach((old) => old.remove());
  const body = make("div", "", "reply");
  body.append(...rich(message));
  if (state && state !== "Done" && state !== "Answer") {
    const bad = state === "Failed" || state === "Not allowed";
    (body.firstElementChild ?? body).prepend(make("span", state, bad ? "state bad" : "state"));
  }
  turn?.append(body);
  if (note) turn?.append(make("p", note, "note"));
  showSize();
  open(true);
}

function showChoices(choices: Choice[]): void {
  list.replaceChildren(
    ...choices.map((choice) => {
      const button = make("button") as HTMLButtonElement;
      button.type = "button";
      button.append(make("b", String(choice.number)), make("span", choice.name || "(no name)", "name"), make("span", choice.kind, "soft"));
      button.disabled = !choice.enabled;
      button.addEventListener("click", () => {
        newTurn(choice.name || `Number ${choice.number}`);
        void send("pick", { number: choice.number });
      });
      const item = make("li");
      item.append(button);
      return item;
    }),
  );
  list.hidden = choices.length === 0;
}

// ----- Going away when nothing is left to read -----

let leaving = 0;
function leaveLater(time: number): void {
  clearTimeout(leaving);
  leaving = setTimeout(() => {
    const used = shell.matches(":hover") || (document.hasFocus() && input.value !== "");
    if (phase !== "idle" || used || large) return leaveLater(3000);
    open(false);
    void invoke("bar_done");
  }, time);
}

// ----- What Hukum does now -----

function show({ kind, text }: Phase): void {
  phase = kind;
  document.body.dataset.phase = kind;
  const busy = kind === "working" || kind === "recognizing";
  input.hidden = busy || kind === "listening";
  wave.hidden = kind !== "listening";
  find("now").hidden = !busy;
  sending.toggleAttribute("hidden", true);
  mic.classList.toggle("on", kind === "listening");
  const speak = kind === "listening" ? "That was all" : "Speak";
  mic.title = speak;
  mic.setAttribute("aria-label", speak);
  mic.toggleAttribute("disabled", kind === "working" || kind === "recognizing");
  // The same button sends and stops.
  const stops = kind === "working" || kind === "speaking" || kind === "listening";
  go.classList.toggle("stop", stops);
  go.title = stops ? "Stop (Esc)" : "Send";
  go.setAttribute("aria-label", stops ? "Stop" : "Send");
  find("up").toggleAttribute("hidden", stops);
  find("square").toggleAttribute("hidden", !stops);
  if (kind === "listening") for (const bar of bars) bar.style.transform = "";
  if (busy) step.textContent = text || (kind === "working" ? "Working" : "Understanding");
  if (kind === "listening") clearTimeout(leaving);
  if (kind === "idle") {
    if (text) {
      newTurn("");
      reply("", text);
      leaveLater(8000);
    } else leaveLater(shell.classList.contains("open") ? 6000 : 700);
  }
}

const bars = Array.from({ length: BARS }, () => make("i"));
wave.append(...bars, make("span", "Listening"));
const levels = new Array<number>(BARS).fill(0);
listen<number>("level", (level) => {
  levels.push(level);
  levels.shift();
  bars.forEach((bar, at) => (bar.style.transform = `scaleY(${(0.08 + (levels[at] ?? 0) * 0.92).toFixed(2)})`));
});

async function send(command: string, args: Record<string, unknown>): Promise<void> {
  show({ kind: "working", text: "" });
  try {
    await invoke(command, args);
  } catch (error) {
    show({ kind: "idle", text: "" });
    reply("", words(error));
  }
}

function stop(): void {
  if (phase === "listening") void invoke("stop_listening");
  else void invoke("stop");
}

// ----- The line -----

find("line").addEventListener("submit", (e) => {
  e.preventDefault();
  if (go.classList.contains("stop")) return stop();
  const text = input.value.trim();
  if (!text) return input.focus();
  newTurn(text);
  input.value = "";
  void send("run", { text });
});
mic.addEventListener("click", async () => {
  try {
    await invoke("listen", { on: phase !== "listening" });
  } catch (error) {
    newTurn("");
    reply("", words(error));
  }
});
find("fold").addEventListener("click", () => {
  open(false);
  input.focus();
});
find("clear").addEventListener("click", async () => {
  await invoke("forget").catch(() => undefined);
  scroll.replaceChildren();
  turn = null;
  open(false);
});
window.addEventListener("keydown", (e) => {
  if (e.key !== "Escape") return;
  if (phase !== "idle") stop();
  else if (shell.classList.contains("open")) open(false);
  else void invoke("set_stage", { stage: "small" });
});

function showTarget(target: Target | null): void {
  find("where").textContent = target ? (target.ok ? `Works in ${target.name}` : `Not in ${target.name}`) : "No window open";
  find("chip").title = target
    ? target.ok ? `Hukum works in this window: ${target.title}` : "Hukum never works in this window. You can still open apps."
    : "You can still open apps.";
  find("dot").className = target?.ok ? "dot" : "dot look";
}

async function refresh(): Promise<void> {
  const state = await invoke<BarState>("bar_state");
  showTarget(state.target);
  input.placeholder = state.hears ? "Say “Hukum”, or write what to do" : "Tell Hukum what to do";
  if (state.busy && phase === "idle") show({ kind: "working", text: "" });
}

listen("opened", () => {
  void refresh();
  input.focus();
  input.select();
});
listen("changed", () => void refresh());
listen<Target | null>("target", showTarget);
listen("expand", () => {
  large = !large;
  if (large && scroll.children.length === 0) scroll.append(make("p", "Nothing here yet. Ask something, or say what to do.", "soft empty"));
  showSize();
  open(large);
});
listen<Phase>("phase", show);
listen<string>("said", newTurn);
listen<{ kind: string; text: string }>("status", ({ kind, text }) => {
  sending.toggleAttribute("hidden", kind !== "sending");
  if (kind === "sending") step.textContent = "Asking the cloud AI";
  else if (text) step.textContent = text;
});
listen<Result>("result", ({ state, message, choices, level }) => {
  const small = state === "Answer" && level === "Local AI";
  reply(state, message, small ? "From the small AI on this PC. It can be wrong." : "");
  showChoices(choices);
  // A finished task needs no answer. Anything else stays until it is read.
  if (state === "Done" || state === "Stopped") leaveLater(6000);
  else if (state === "Answer") leaveLater(20000 + message.length * 40);
  else clearTimeout(leaving);
});
float(() => [shell]);
open(false);
void refresh();
