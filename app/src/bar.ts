import { find, float, invoke, listen, make, words, type Phase, type Place } from "./common.js";
import { Orb } from "./orb.js";
import { rich } from "./rich.js";

interface Choice { number: number; name: string; kind: string; enabled: boolean }
interface Who { name: string; model: string; cloud: boolean }
interface Result { state: string; message: string; choices: Choice[]; level: string; by: Who | null }
interface BarState { busy: boolean; hears: boolean; mic_problem: string; mic_denied: boolean }

const go = find<HTMLButtonElement>("go");
const say = find("say");
const said = find("words");
const input = find<HTMLInputElement>("text");
const sending = find("sending");
const looking = find("looking");
const card = find("card");
const scroll = find("scroll");
const list = find("list");
const orb = new Orb(find<HTMLCanvasElement>("picture"));

/** What fits into the pill. Anything longer gets the card below it. */
const SHORT = 44;
const SHRINK = 260;

let phase: Phase["kind"] = "idle";
let rest = "";
let denied = false;
let small = false;

// ----- Large and small. When nobody needs it, only the small drop stays. -----

const { measure } = float(() => {
  const [size, top, light] = small ? [30, 6, 5] : [60, 8, 14];
  const place: Place = { x: (innerWidth - size) / 2, y: top, width: size, height: size, corner: size / 2, glass: false, light };
  return small ? [place] : [place, find("pill"), card];
});

let shrinking = 0;
function setSmall(on: boolean): void {
  if (on === small) return;
  small = on;
  document.body.classList.toggle("small", on);
  clearTimeout(shrinking);
  // The window may only lose a part after the drop has left it.
  if (on) shrinking = setTimeout(() => {
    measure();
    void invoke("bar_done");
  }, SHRINK);
  else measure();
}

let leaving = 0;
function leaveLater(time: number): void {
  clearTimeout(leaving);
  leaving = setTimeout(() => {
    const used = document.body.matches(":hover") || (document.hasFocus() && input.value !== "");
    if (phase !== "idle" || used) return leaveLater(2000);
    putAway();
  }, time);
}

function putAway(): void {
  closeCard();
  write(false);
  tell(rest);
  setSmall(true);
}

// ----- The pill -----

function tell(text: string): void {
  said.textContent = text;
  said.title = text.length > SHORT ? text : "";
}

function write(on: boolean): void {
  input.hidden = !on;
  say.hidden = on;
  if (on) input.focus();
  else input.value = "";
  showButton();
}

/** One button: it speaks, sends or stops. */
function showButton(): void {
  const does = phase !== "idle" ? "stop" : !input.hidden && input.value.trim() ? "send" : "speak";
  const title = { stop: "Stop (Esc)", send: "Send", speak: "Speak" }[does];
  go.title = title;
  go.setAttribute("aria-label", title);
  for (const icon of go.querySelectorAll<SVGElement>("svg")) icon.toggleAttribute("hidden", icon.dataset.icon !== does);
  go.dataset.does = does;
}

function show({ kind, text }: Phase): void {
  const before = phase;
  phase = kind;
  document.body.dataset.phase = kind;
  orb.set(kind);
  sending.toggleAttribute("hidden", true);
  looking.toggleAttribute("hidden", true);
  if (kind === "idle") {
    if (text) result({ state: "", message: text, choices: [], level: "", by: null });
    else if (before === "listening" || before === "recognizing" || before === "speaking") {
      if (card.hidden && before !== "speaking") tell(rest);
      leaveLater(card.hidden ? 2500 : 9000);
    }
  } else {
    clearTimeout(leaving);
    setSmall(false);
    write(false);
    if (kind !== "speaking") closeCard();
    if (kind === "listening") tell("Listening to you...");
    else if (kind === "recognizing") tell("Understanding...");
    else if (kind === "working" && text) tell(text);
    else if (kind === "working" && before !== "working") tell(heard || "Working...");
  }
  if (kind !== "recognizing") heard = "";
  showButton();
}

let heard = "";
listen<string>("said", (text) => {
  heard = `“${text}”`;
  tell(heard);
});
listen<{ kind: string; text: string }>("status", ({ kind, text }) => {
  sending.toggleAttribute("hidden", kind !== "sending");
  // From the first picture until the end of the task, as long as the frame.
  if (kind === "looking") looking.toggleAttribute("hidden", false);
  if (text) tell(text);
});
listen<number>("level", (level) => orb.hear(level));

// ----- What came out -----

function closeCard(): void {
  card.hidden = list.hidden = true;
  scroll.replaceChildren();
}

const source = ({ name, model, cloud }: Who): string => `From ${name}, ${model}, ${cloud ? "in the cloud" : "on this PC"}.`;

function result({ state, message, choices, level, by }: Result): void {
  setSmall(false);
  closeCard();
  const answer = state === "Answer";
  const short = !answer && choices.length === 0 && message.length <= SHORT && !message.includes("\n");
  if (short) {
    tell(message || state);
    if (by) said.title = source(by);
  } else {
    tell(answer || !state ? rest : state);
    scroll.append(...rich(message));
    if (by) scroll.append(make("p", source(by), "note"));
    else if (answer && level === "Local AI") scroll.append(make("p", "From the small AI on this PC. It can be wrong.", "note"));
    showChoices(choices);
    card.hidden = false;
    scroll.scrollTop = 0;
  }
  // A list waits for its answer. Everything else leaves after it was read.
  if (choices.length > 0) clearTimeout(leaving);
  else leaveLater((short ? 4000 : 9000) + message.length * 45);
}
listen<Result>("result", result);

function showChoices(choices: Choice[]): void {
  list.replaceChildren(
    ...choices.map((choice) => {
      const button = make("button") as HTMLButtonElement;
      button.type = "button";
      button.append(make("b", String(choice.number)), make("span", choice.name || "(no name)", "name"), make("span", choice.kind, "soft"));
      button.disabled = !choice.enabled;
      button.addEventListener("click", () => void send("pick", { number: choice.number }));
      const item = make("li");
      item.append(button);
      return item;
    }),
  );
  list.hidden = choices.length === 0;
}

// ----- What the user does -----

function failed(error: unknown): void {
  phase = "idle";
  show({ kind: "idle", text: words(error) });
}

async function send(command: string, args: Record<string, unknown>): Promise<void> {
  show({ kind: "working", text: "" });
  await invoke(command, args).catch(failed);
}

function stop(): void {
  if (phase === "listening") void invoke("stop_listening");
  else void invoke("stop");
}

find("pill").addEventListener("submit", (e) => {
  e.preventDefault();
  if (go.dataset.does === "stop") return stop();
  if (go.dataset.does === "send") {
    const text = input.value.trim();
    heard = `“${text}”`;
    return void send("run", { text });
  }
  // Enter in the empty line does not mean "speak".
  if (document.activeElement === input) return;
  if (denied) return void invoke("open_mic_settings");
  void invoke("listen", { on: true }).catch(failed);
});
input.addEventListener("input", showButton);
input.addEventListener("blur", () => {
  if (!input.value) write(false);
});
window.addEventListener("keydown", (e) => {
  if (e.key !== "Escape") return;
  if (phase === "idle") putAway();
  else stop();
});
window.addEventListener("contextmenu", (e) => {
  if (e.target !== input) void invoke("menu");
});

/** The drop and the text can be pressed, or pulled to another place. */
function pressOrPull(element: HTMLElement, press: () => void): void {
  let from: { x: number; y: number } | null = null;
  element.addEventListener("pointerdown", (e) => {
    if (e.button === 0) from = { x: e.screenX, y: e.screenY };
  });
  window.addEventListener("pointermove", (e) => {
    if (!from || Math.hypot(e.screenX - from.x, e.screenY - from.y) < 5) return;
    from = null;
    if (e.buttons & 1) void invoke("pull");
  });
  element.addEventListener("click", () => {
    // After a pull there is no press. The keyboard has no pointer.
    if (from || element.matches(":focus-visible")) press();
    from = null;
  });
}
function open(): void {
  setSmall(false);
  if (phase === "idle") write(true);
  leaveLater(12000);
}
pressOrPull(find("orb"), open);
pressOrPull(say, open);

async function refresh(): Promise<void> {
  const now = await invoke<BarState>("bar_state");
  const before = rest;
  denied = now.mic_denied;
  rest = now.mic_problem || (now.hears ? "Say “Hukum”" : "Click to speak");
  if (said.textContent === before) tell(rest);
  if (now.busy && phase === "idle") show({ kind: "working", text: "" });
}

listen("opened", open);
listen("away", () => {
  if (phase === "idle") putAway();
});
listen("changed", () => void refresh());
listen<Phase>("phase", show);
showButton();
void refresh();
leaveLater(12000);
