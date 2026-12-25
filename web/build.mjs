// Builds the page and the test sky. An app is one document, because its frame has no network.
import { build } from "esbuild";
import { copyFile, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";

const here = (path) => fileURLToPath(new URL(path, import.meta.url));
const options = { bundle: true, minify: true, target: "es2022", legalComments: "none" };

for (const dist of ["page/dist", "sky/dist"]) {
  await rm(here(dist), { recursive: true, force: true });
  await mkdir(here(dist));
}

await build({ ...options, entryPoints: [here("page/page.js")], outfile: here("page/dist/page.js") });
for (const file of ["index.html", "page.css"]) {
  await copyFile(here(`page/${file}`), here(`page/dist/${file}`));
}
await copyFile(here("../crates/discord/assets/icon.png"), here("page/dist/icon.png"));

const sky = await build({ ...options, entryPoints: [here("sky/sky.js")], write: false });
const script = sky.outputFiles[0].text.replaceAll("</script", "<\\/script");
const shell = await readFile(here("sky/sky.html"), "utf8");
const app = shell.replace("/*SCRIPT*/", () => script);
await writeFile(here("sky/dist/sky.html"), app);
console.log(`sky/dist/sky.html ${(app.length / 1024).toFixed(0)} KiB`);
