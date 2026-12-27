// Offline structural checks only. Do not execute prototype code or access a browser.
import { readFileSync } from "node:fs";
import { Script } from "node:vm";

const pages = ["capture", "arrival", "pins", "clipboard", "preferences", "island"];
let errors = 0;
function report(path, reason) {
  console.error(path, reason);
  errors++;
}
function read(path) {
  try {
    const data = readFileSync(new URL("../docs/next/prototypes/" + path, import.meta.url), "utf8");
    if (!data.trim()) report(path, "empty");
    return data;
  } catch (e) {
    report(path, e.code);
    return "";
  }
}

for (const name of [...pages, ""]) {
  const folder = name ? name + "/" : "";
  const path = folder + "index.html";
  const html = read(path);
  read(folder + (name ? "notes.md" : "acceptance.md"));
  if (!html) continue;
  if (!/<title>\s*[^<]+<\/title>/i.test(html) || !/<meta\s+charset=["']?utf-8/i.test(html)) report(path, "expected title and UTF-8");
  if (/\b(?:src|href|poster)\s*=\s*["']\s*(?:https?:|\/\/|file:)|@import\s|url\(\s*["']?(?:https?:|\/\/|file:)|<script\b[^>]*\bsrc\s*=/i.test(html)) report(path, "external resource or script");
  const block = [...html.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script\s*>/gi)];
  if (name && !block.length) report(path, "missing interactive script");
  for (const [, attrs, js] of block) {
    if (/application\/json/i.test(attrs)) continue;
    try { new Script(js, { filename: path }); }
    catch (error) { report(path, error.message); }
  }
  if (!name) {
    for (const page of pages) {
      if (!html.includes('href="' + page + '/index.html"')) report(path, "missing link to " + page);
    }
  }
}
if (errors) process.exitCode = 1;
else console.log("PASS: six pages, six notes, index links, acceptance file and inline script syntax. Interaction requires separate checks.");
