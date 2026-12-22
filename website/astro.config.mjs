import { defineConfig } from "astro/config";
import starlight from "@astrojs/starlight";
import starlightLlmsTxt from "starlight-llms-txt";
import markdownMirrors from "./src/integrations/markdown-mirrors.mjs";

export default defineConfig({
  site: "https://obenno.github.io",
  base: "/synten",
  integrations: [
    starlight({
      title: "synten",
      description:
        "Native Rust reimplementation of JCVI's MCscan (jcvi.compara) comparative-genomics synteny module with upstream LAST.",
      favicon: "/favicon.svg",
      logo: {
        src: "./src/assets/synten-logo.svg",
        alt: "synten logo",
      },
      head: [
        {
          tag: "link",
          attrs: { rel: "preconnect", href: "https://fonts.googleapis.com" },
        },
        {
          tag: "link",
          attrs: {
            rel: "preconnect",
            href: "https://fonts.gstatic.com",
            crossorigin: "",
          },
        },
        {
          tag: "link",
          attrs: {
            rel: "stylesheet",
            href: "https://fonts.googleapis.com/css2?family=IBM+Plex+Mono:wght@400;500;600&family=IBM+Plex+Sans:wght@400;500;600;700&display=swap",
          },
        },
      ],
      social: [
        {
          icon: "github",
          label: "GitHub",
          href: "https://github.com/obenno/synten",
        },
      ],
      editLink: {
        baseUrl: "https://github.com/obenno/synten/edit/dev/website/",
      },
      customCss: ["./src/styles/custom.css"],
      components: {
        Head: "./src/components/Head.astro",
        PageTitle: "./src/components/PageTitle.astro",
      },
      sidebar: [
        {
          label: "Getting Started",
          items: [
            { label: "Overview & Scope", slug: "getting-started/overview" },
            { label: "Installation", slug: "getting-started/installation" },
            { label: "Quickstart", slug: "getting-started/quickstart" },
          ],
        },
        {
          label: "Guides",
          items: [
            {
              label: "Pairwise & Self Synteny",
              slug: "guides/pairwise-and-self-synteny",
            },
            {
              label: "Input Prep, Multi-Species & Visualization",
              slug: "guides/input-prep-and-visualization",
            },
            {
              label: "Migrating from JCVI MCscan",
              slug: "guides/jcvi-migration",
            },
            {
              label: "Benchmarks & Parity",
              slug: "guides/benchmarks-and-parity",
            },
            {
              label: "Troubleshooting",
              slug: "guides/troubleshooting",
            },
          ],
        },
        {
          label: "Reference",
          items: [
            { label: "CLI Reference", slug: "reference/cli" },
            {
              label: "Input & Output Formats",
              slug: "reference/formats",
            },
            { label: "Licensing & GPL Compliance", slug: "reference/licensing" },
            { label: "Glossary", slug: "reference/glossary" },
          ],
        },
        {
          label: "AI Agents",
          items: [
            { label: "Using synten with AI Agents", slug: "agents/overview" },
          ],
        },
      ],
      plugins: [
        starlightLlmsTxt({
          projectName: "synten",
          description:
            "Native Rust reimplementation of JCVI's MCscan (jcvi.compara) comparative-genomics synteny module using upstream LAST (lastdb/lastal) as external executables.",
          details:
            "Important notes:\n\n- Offline saved-hit mode runs all downstream stages (blastfilter, scan, liftover, quota, mcscan, cscore, screen, simple, depth, summary) with zero external LAST binaries installed.\n- Live alignment requires explicit --dbtype prot|nucl (or --mode protein|cds) unless --jcvi-compat is passed.\n- Standalone Linux/macOS archives and npm platform packages bundle synten (MIT OR Apache-2.0) alongside unmodified LAST v1655 (GPL-3.0-or-later).",
          promote: [
            "getting-started/overview",
            "getting-started/installation",
            "getting-started/quickstart",
            "reference/cli",
            "reference/formats",
          ],
          customSelectors: {
            all: [".sl-anchor-link", ".synten-md-bar"],
          },
        }),
      ],
    }),
    markdownMirrors(),
  ],
});
