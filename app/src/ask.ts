import { find, float, invoke, listen } from "./common.js";

interface Question { id: number; kind: "approve" | "resume" | "switch" | "text"; app: string; window: string; action: string; why: string; may_always: boolean }

const yes = find<HTMLButtonElement>("yes");
const always = find<HTMLButtonElement>("always");
const no = find<HTMLButtonElement>("no");
const text = find<HTMLInputElement>("text");
let now: Question | null = null;
let ends = 0;

async function show(): Promise<void> {
  now = await invoke<Question | null>("question");
  if (!now) {
    for (const id of ["title", "action", "app", "window", "why"]) find(id).textContent = "";
    yes.disabled = always.disabled = true;
    return;
  }
  const { kind } = now;
  find("title").textContent =
    { approve: "Allow this one action?", resume: "Hukum paused. Continue?", switch: "Ask another AI?", text: "Hukum has a question" }[kind];
  find("action").textContent = kind === "approve" ? now.action : kind === "switch" ? `${now.why} ${now.action}` : now.why;
  find("where").hidden = kind !== "approve";
  find("app").textContent = now.app;
  find("window").textContent = now.window;
  find("why").textContent = now.why;
  text.hidden = kind !== "text";
  text.value = "";
  yes.textContent = { approve: "Allow once", resume: "Continue", switch: `Ask ${now.app}`, text: "Answer" }[kind];
  no.textContent = kind === "approve" || kind === "switch" ? "No" : "Stop";
  ends = Date.now() + 60_000;
  // A click meant for another window must not land on Allow.
  always.hidden = !now.may_always;
  yes.disabled = always.disabled = true;
  setTimeout(() => (yes.disabled = always.disabled = false), 700);
  (kind === "text" ? text : no).focus();
  tick();
}

function tick(): void {
  const left = Math.max(0, Math.ceil((ends - Date.now()) / 1000));
  find("time").textContent = now ? `No answer in ${left} s means No` : "";
}

function reply(agree: boolean, forever = false): void {
  if (!now) return;
  const { id, kind } = now;
  if (kind === "text" && agree && !text.value.trim()) return text.focus();
  now = null;
  if (kind === "text" && agree) void invoke("answer_text", { id, text: text.value });
  else void invoke("answer", { id, yes: agree, always: forever });
}

yes.addEventListener("click", () => reply(true));
always.addEventListener("click", () => reply(true, true));
no.addEventListener("click", () => reply(false));
find("close").addEventListener("click", () => reply(false));
text.addEventListener("keydown", (e) => {
  if (e.key === "Enter" && !yes.disabled) reply(true);
});
setInterval(tick, 500);
listen("question", () => void show());
float(() => [find("card")]);
void show();
