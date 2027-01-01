import { find, invoke, make, words } from "./common.js";

interface Checked { structured: boolean; functions: boolean; sees: "thousand" | "pixels" | null }
interface KeyRow {
  number: number; name: string; permitted: string | null;
  health: { state: "new" | "good" | "limited" | "resting" | "bad"; text: string; requests_today: number; failed_today: number; tokens_today: number; per_minute: number | null };
}
interface Service {
  id: string; name: string; company: string; data: string; key_page: string; needs_key: boolean; takes_key: boolean; has_key: boolean;
  model: string; usual_model: string; base: string; local: boolean; agreed: boolean; consent: string; checked: Checked | null; keys: KeyRow[];
}
interface List { private: boolean; cloud_first: boolean; first: string | null; then: string | null; services: Service[] }

const first = find<HTMLSelectElement>("first");
const then = find<HTMLSelectElement>("then");
const order = find<HTMLSelectElement>("order");
const rows = new Map<string, (all: List, service: Service) => void>();

const place = (service: Service): string => (service.local ? "on this PC" : "in the cloud");

/** Is everything there that a test needs? */
const complete = (service: Service): boolean =>
  service.agreed && service.model !== "" && service.base !== "" && (service.has_key || !service.needs_key);

function state(all: List, service: Service): string {
  if (service.base === "" || (service.needs_key && !service.has_key)) return "Not set up";
  if (!service.agreed) return "Needs your consent";
  if (service.model === "") return "Needs a model";
  if (!service.checked) return "Not tested";
  return service.id === all.first ? "Asked first" : service.id === all.then ? "Asked second" : "Ready";
}

function button(text: string, press: () => void): HTMLButtonElement {
  const element = make("button", text) as HTMLButtonElement;
  element.type = "button";
  element.addEventListener("click", press);
  return element;
}

function field(label: string, type = "text"): HTMLInputElement {
  const input = make("input") as HTMLInputElement;
  input.type = type;
  input.autocomplete = "off";
  input.spellcheck = false;
  input.setAttribute("aria-label", label);
  return input;
}

function form(send: () => void, ...parts: HTMLElement[]): HTMLElement {
  const element = make("form", "", "row");
  element.append(...parts);
  element.addEventListener("submit", (e) => {
    e.preventDefault();
    send();
  });
  return element;
}

const submit = (text: string): HTMLButtonElement => make("button", text) as HTMLButtonElement;

/** One service. It is made once, so that a new state never closes it or empties a field. */
function build(start: Service): HTMLElement {
  const { id, name } = start;
  let now = start;
  const box = make("details", "", "service");
  const badge = make("span", "", "soft");
  const head = make("summary");
  head.append(make("b", name), badge);

  const about = make("p", "", "soft");
  const result = make("p", "", "result");
  result.setAttribute("role", "status");
  const able = make("ul", "", "able soft");

  let running = false;
  const attempt = async <T>(waiting: string, job: () => Promise<T>, done: (value: T) => string): Promise<void> => {
    if (running) return;
    running = true;
    result.className = "result";
    result.textContent = waiting;
    try {
      result.textContent = done(await job());
    } catch (error) {
      result.className = "result bad";
      result.textContent = words(error);
    }
    running = false;
    await showServices();
  };

  // The address, only for the user's own service
  const base = field("Web address of the service");
  base.placeholder = "https://example.com/v1";
  const model = field(`Model of ${name}`);
  const known = make("datalist");
  known.id = `models-${id}`;
  model.setAttribute("list", known.id);
  const setUp = (): void =>
    void attempt("", () => invoke<boolean>("set_service", { id, model: model.value, base: base.value }), (deleted) => {
      // Show what was saved, not what was typed.
      base.value = model.value = "";
      return deleted ? "Saved. The old key was deleted, because it was for another address." : "Saved. Test it before you use it.";
    });
  const address = form(setUp, base, submit("Save address"));

  // Consent
  const consent = make("div", "", "consent");
  const text = make("p");
  const agree = button("", () => void attempt("", () => invoke("give_consent", { id }), () => "You agreed. You can take it back with Remove."));
  const buttons = make("div", "", "row");
  buttons.append(agree);
  consent.append(text, buttons);

  // Key
  const key = field(`API key of ${name}`, "password");
  const keyNote = make("p", "", "soft");
  const getKey = button(`Get a key from ${start.company}`, () =>
    void attempt("", () => invoke("open_key_page", { id }), () => "The page is open in your browser. Make a key there, copy it, and paste it here."),
  );
  getKey.className = "link";
  getKey.setAttribute("role", "link");
  getKey.title = `https://${start.key_page}`;
  const keyForm = form(() => {
    const value = key.value;
    key.value = "";
    void attempt("", () => invoke("save_key", { id, key: value }), () => "Saved in Windows Credential Manager.");
  }, key, submit("Save key"));

  // More keys, only for H Company
  const more = make("div", "", "keys");
  const keyList = make("div");
  const keyName = field("Name of the other key");
  keyName.placeholder = "Name, such as Spare key";
  keyName.maxLength = 40;
  const moreKey = field("The other key", "password");
  moreKey.placeholder = "Paste the other key";
  const whose = make("select") as HTMLSelectElement;
  whose.setAttribute("aria-label", "Whose key is it");
  for (const [value, text] of [["same", "From the same account"], ["other", "From another account"]] as const) {
    const option = make("option", text) as HTMLOptionElement;
    option.value = value;
    whose.append(option);
  }
  const permit = make("label", "", "permit");
  const permitBox = make("input") as HTMLInputElement;
  permitBox.type = "checkbox";
  permit.append(permitBox, make("span", "H Company allowed me to use this other account. Its terms allow each person only one."));
  permit.hidden = true;
  whose.addEventListener("change", () => {
    permit.hidden = whose.value !== "other";
    permitBox.checked = false;
  });
  const addForm = form(() => {
    const args = { name: keyName.value, key: moreKey.value, other: whose.value === "other", allowed: permitBox.checked };
    moreKey.value = "";
    void attempt("", () => invoke("add_key", args), () => {
      keyName.value = "";
      whose.value = "same";
      permit.hidden = true;
      permitBox.checked = false;
      return "Saved in Windows Credential Manager. It helps if an earlier key does not work.";
    });
  }, keyName, moreKey, whose, submit("Add key"));
  more.append(
    make("b", "Keys"),
    make("p", "The keys take turns. If one is refused, or H Company has a problem with it, the next one goes on. A rate limit counts for all keys together, and Hukum waits for it.", "soft"),
    keyList, addForm, permit,
  );
  const keyLine = (row: KeyRow, usable: boolean): HTMLElement => {
    const { health } = row;
    const line = make("div", "", `key ${health.state}`);
    const head = make("div", "", "line");
    head.append(make("b", row.name), make("span", health.text, "soft"));
    const limit = health.per_minute ? ` Limit: ${health.per_minute} a minute.` : "";
    const failed = health.failed_today ? `, ${health.failed_today} without an answer` : "";
    const use = `Today: ${health.requests_today} ${health.requests_today === 1 ? "request" : "requests"}${failed}, ${health.tokens_today.toLocaleString("en")} tokens.${limit}`;
    const buttons = make("div", "", "row");
    const check = button("Check", () => void attempt(`Checking ${row.name}`, () => invoke("test_key", { number: row.number }), () => `${row.name} works.`));
    check.disabled = !usable;
    buttons.append(check);
    if (row.number !== 1)
      buttons.append(button("Delete", () => void attempt("", () => invoke("remove_key", { number: row.number }), () => `${row.name} was deleted.`)));
    line.append(head, make("p", `${use}${row.permitted ? ` Another account, allowed by H Company as you said on ${row.permitted}.` : ""}`, "soft"), buttons);
    return line;
  };

  // Model
  const modelForm = form(setUp, model, known, submit("Save model"));
  const list = button("Show models", () =>
    void attempt(`Asking ${name} for its models`, () => invoke<string[]>("list_models", { id }), (names) => {
      known.replaceChildren(
        ...names.map((model) => {
          const option = make("option") as HTMLOptionElement;
          option.value = model;
          return option;
        }),
      );
      return names.length > 0 ? `${names.length} ${names.length === 1 ? "model" : "models"}. Click the model field to choose one.` : "It did not name any models.";
    }),
  );
  modelForm.append(list);

  const test = button("Test", () =>
    void attempt(`Sending a made-up test to ${name}`, () => invoke<Checked>("test_service", { id }), () => "It works. You can choose it above."),
  );
  const testNote = make("p", "", "soft");
  const remove = button("Remove", () => {
    key.value = "";
    known.replaceChildren();
    void attempt("", () => invoke("remove_service", { id }), () => "Removed. Hukum does not ask it any more.");
  });
  const last = make("div", "", "row");
  last.append(test, remove);
  box.append(head, about, address, consent, keyForm, keyNote, more, modelForm, last, testNote, able, result);

  // What the user is typing is never replaced.
  const fill = (input: HTMLInputElement, old: string, value: string): void => {
    if (input.value === old || input.value === "") input.value = value;
  };
  fill(base, "", start.base);
  fill(model, "", start.model);

  rows.set(id, (all, service) => {
    const known = service.base !== "";
    fill(base, now.base, service.base);
    fill(model, now.model, service.model);
    now = service;
    badge.textContent = state(all, service);
    box.classList.toggle("ready", complete(service) && service.checked !== null);
    about.textContent = !known
      ? "Any service or program that works like OpenAI. A program on this PC may start with http://127.0.0.1."
      : service.local
        ? "Runs on this PC. What you say does not leave it."
        : `Your requests go to ${service.company || "this service"} on the internet. ${service.data}`;
    address.hidden = service.id !== "custom";
    consent.hidden = service.agreed || !service.consent;
    text.textContent = service.consent;
    agree.textContent = all.private ? "Agree and turn off Private Mode" : "Agree";
    keyForm.hidden = keyNote.hidden = !service.takes_key || !known;
    key.placeholder = service.has_key ? "A key is saved" : service.needs_key ? "Paste your key" : "Paste a key, if it needs one";
    const kept = "Windows Credential Manager keeps it, and Hukum never shows it again.";
    const host = service.key_page.split("/")[0];
    keyNote.replaceChildren(...(service.key_page ? [getKey, ` (${host}). `] : []), kept);
    more.hidden = service.keys.length === 0;
    keyList.replaceChildren(...service.keys.map((row) => keyLine(row, service.agreed && !all.private)));
    modelForm.hidden = last.hidden = testNote.hidden = !known;
    model.placeholder = service.usual_model || "Name of the model";
    list.disabled = !service.agreed || (service.needs_key && !service.has_key);
    test.disabled = !complete(service);
    testNote.textContent = service.local
      ? "The test uses a made-up window and a made-up picture."
      : "The test sends a made-up window and a made-up picture, nothing of yours. The service may charge a very small amount.";
    able.hidden = !service.checked;
    if (service.checked) {
      const { structured, functions, sees } = service.checked;
      able.replaceChildren(
        make("li", `Answers in the form Hukum needs: ${structured ? "yes" : "no"}`),
        make("li", `Calls functions: ${functions ? "yes" : id === "holo" ? "not used" : "no"}`),
        make("li", `Finds things in a picture: ${sees ? "yes" : "no, so it never gets one"}`),
      );
    }
  });
  return box;
}

function choices(select: HTMLSelectElement, none: string, chosen: string | null, services: Service[]): void {
  const option = (value: string, text: string): HTMLOptionElement => {
    const element = make("option", text) as HTMLOptionElement;
    element.value = value;
    return element;
  };
  select.replaceChildren(option("", none), ...services.map((s) => option(s.id, `${s.name} (${place(s)})`)));
  select.value = chosen ?? "";
}

export async function showServices(): Promise<void> {
  const all = await invoke<List>("services");
  const box = find("services");
  for (const service of all.services) {
    if (!rows.has(service.id)) box.append(build(service));
    rows.get(service.id)?.(all, service);
  }
  // Only tested ones can be chosen. The present choice is always shown.
  const usable = all.services.filter((s) => (complete(s) && s.checked) || s.id === all.first || s.id === all.then);
  choices(first, "Nobody, only the AI on this PC", all.first, usable);
  choices(then, "Nobody, ask me first", all.then, usable.filter((s) => s.id !== all.first));
  then.disabled = order.disabled = !all.first;
  order.value = all.cloud_first ? "cloud" : "local";

  const active = all.services.find((s) => s.id === all.first);
  const line = find("active");
  if (!active) line.textContent = "Now: only the AI on this PC. Nothing goes to the cloud.";
  else {
    const missing =
      all.private && !active.local ? " Private Mode is on, so it is not asked." :
      complete(active) ? "" : ` It is not asked yet: ${state(all, active).toLowerCase()}.`;
    const service = `${active.name} with ${active.model || "no model"}, ${place(active)}`;
    line.textContent = `Now: ${all.cloud_first ? `${service}, then the AI on this PC` : `the AI on this PC, then ${service}`}.${missing}`;
  }
}

async function choose(): Promise<void> {
  const result = find("choose-result");
  result.className = "result";
  result.textContent = "";
  try {
    const second = then.value === first.value ? "" : then.value;
    await invoke("choose_services", { first: first.value || null, then: second || null });
    await invoke("set_cloud_first", { on: order.value === "cloud" });
  } catch (error) {
    result.className = "result bad";
    result.textContent = words(error);
  }
  await showServices();
}
first.addEventListener("change", () => void choose());
then.addEventListener("change", () => void choose());
order.addEventListener("change", () => void choose());
