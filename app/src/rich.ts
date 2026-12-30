import { make } from "./common.js";

/** `code`, **bold** and plain words. Never as HTML: a model wrote this. */
function inline(text: string): (Node | string)[] {
  return text.split(/(`[^`]+`|\*\*[^*]+\*\*)/).filter(Boolean).map((part) => {
    if (part.length > 2 && part.startsWith("`") && part.endsWith("`")) return make("code", part.slice(1, -1));
    if (part.length > 4 && part.startsWith("**") && part.endsWith("**")) return make("b", part.slice(2, -2));
    return part;
  });
}

function code(text: string): HTMLElement {
  const box = make("div", "", "code");
  const pre = make("pre");
  pre.append(make("code", text));
  const copy = make("button", "Copy", "plain") as HTMLButtonElement;
  copy.type = "button";
  copy.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(text);
      copy.textContent = "Copied";
    } catch {
      copy.textContent = "Not copied";
    }
    setTimeout(() => (copy.textContent = "Copy"), 1500);
  });
  box.append(pre, copy);
  return box;
}

/** The small part of Markdown that answers use. */
export function rich(text: string): HTMLElement[] {
  const out: HTMLElement[] = [];
  const lines = text.replace(/\r/g, "").split("\n");
  let items: HTMLElement | null = null;
  for (let at = 0; at < lines.length; at++) {
    const line = lines[at] ?? "";
    if (line.trimStart().startsWith("```")) {
      const block: string[] = [];
      while (++at < lines.length && !(lines[at] ?? "").trimStart().startsWith("```")) block.push(lines[at] ?? "");
      out.push(code(block.join("\n")));
      items = null;
      continue;
    }
    const point = /^\s*(?:([-*])|\d+[.)])\s+(.*)$/.exec(line);
    if (point) {
      const tag = point[1] ? "UL" : "OL";
      if (items?.tagName !== tag) {
        items = make(tag.toLowerCase());
        out.push(items);
      }
      const item = make("li");
      item.append(...inline(point[2] ?? ""));
      items.append(item);
      continue;
    }
    if (!line.trim()) {
      // An empty line between points does not start a new list.
      if (!/^\s*(?:[-*]|\d+[.)])\s/.test(lines[at + 1] ?? "")) items = null;
      continue;
    }
    items = null;
    const heading = /^#{1,6}\s+(.*)$/.exec(line);
    const paragraph = make("p");
    if (heading) paragraph.append(make("b", heading[1]));
    else paragraph.append(...inline(line));
    out.push(paragraph);
  }
  return out;
}
