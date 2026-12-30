// TypeScript only writes the scripts. The pages and styles are copied as is.
import { copyFileSync, readdirSync } from "node:fs";
for (const file of readdirSync("src")) {
  if (/\.(html|css)$/.test(file)) copyFileSync(`src/${file}`, `dist/${file}`);
}
