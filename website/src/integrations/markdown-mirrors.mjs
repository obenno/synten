import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

/**
 * Strip YAML frontmatter and top-level MDX `import` / `export` lines while
 * preserving fenced code blocks (including ```mermaid and code examples with
 * `import` statements) verbatim.
 */
export function cleanMarkdownSource(rawContent) {
  let title = "";
  let description = "";
  let body = rawContent;

  const fmMatch = /^---\r?\n([\s\S]*?)\r?\n---\r?\n?/.exec(rawContent);
  if (fmMatch) {
    const fm = fmMatch[1];
    const titleMatch = /^title:\s*(?:"([^"]+)"|'([^']+)'|(.+))\s*$/m.exec(fm);
    const descMatch = /^description:\s*(?:"([^"]+)"|'([^']+)'|(.+))\s*$/m.exec(fm);
    title = (titleMatch?.[1] ?? titleMatch?.[2] ?? titleMatch?.[3] ?? "").trim();
    description = (descMatch?.[1] ?? descMatch?.[2] ?? descMatch?.[3] ?? "").trim();
    body = rawContent.slice(fmMatch[0].length);
  }

  const lines = body.split(/\r?\n/);
  const kept = [];
  let inFence = false;
  let fenceChar = "";
  let fenceLen = 0;

  for (const line of lines) {
    const fenceMatch = /^\s*(`{3,}|~{3,})/.exec(line);
    if (fenceMatch) {
      const marker = fenceMatch[1];
      if (!inFence) {
        inFence = true;
        fenceChar = marker[0];
        fenceLen = marker.length;
      } else if (marker[0] === fenceChar && marker.length >= fenceLen && /^\s*(`{3,}|~{3,})\s*$/.test(line)) {
        inFence = false;
        fenceChar = "";
        fenceLen = 0;
      }
      kept.push(line);
      continue;
    }

    if (!inFence && /^\s*(import|export)\s+/.test(line)) {
      continue;
    }

    kept.push(line);
  }

  const headerLines = [];
  if (title) {
    headerLines.push(`# ${title}`, "");
  }
  if (description) {
    headerLines.push(`> ${description}`, "");
  }

  const cleanedBody = kept.join("\n").replace(/^\n+/, "");
  return `${headerLines.join("\n")}${cleanedBody}\n`;
}

function walkDocs(dir, relPrefix = "") {
  const results = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const abs = path.join(dir, entry.name);
    const rel = relPrefix ? `${relPrefix}/${entry.name}` : entry.name;
    if (entry.isDirectory()) {
      results.push(...walkDocs(abs, rel));
    } else if (entry.isFile() && /\.(md|mdx)$/i.test(entry.name)) {
      results.push({ abs, rel });
    }
  }
  return results;
}

/**
 * Astro integration that emits clean raw `.md` mirrors for every docs page
 * alongside the HTML build (`<slug>.md` and `index.md`).
 */
export default function markdownMirrorsIntegration() {
  let docsDir = "";
  return {
    name: "synten-markdown-mirrors",
    hooks: {
      "astro:config:setup"({ config }) {
        docsDir = path.join(fileURLToPath(config.root), "src", "content", "docs");
      },
      "astro:build:done"({ dir, logger }) {
        const outDir = fileURLToPath(dir);
        if (!docsDir || !fs.existsSync(docsDir)) return;

        const files = walkDocs(docsDir);
        let count = 0;
        for (const { abs, rel } of files) {
          const raw = fs.readFileSync(abs, "utf8");
          const cleaned = cleanMarkdownSource(raw);
          const mdRel = rel.replace(/\.mdx$/i, ".md");
          const dest = path.join(outDir, mdRel);
          fs.mkdirSync(path.dirname(dest), { recursive: true });
          fs.writeFileSync(dest, cleaned, "utf8");
          count += 1;
        }
        logger.info(`Emitted ${count} raw Markdown mirrors (*.md)`);
      },
    },
  };
}
