import starlight from "@astrojs/starlight";
import { defineConfig } from "astro/config";
import starlightLinksValidator from "starlight-links-validator";

export default defineConfig({
  site: "https://mgl.github.io",
  base: "/rdu",
  // The images come from the repository's assets directory, outside this one.
  vite: { server: { fs: { allow: [".."] } } },
  integrations: [
    starlight({
      title: "rdu",
      description:
        "rdu is a fast disk usage analyzer for Linux: an interactive terminal browser, scriptable output and gdu-compatible JSON reports.",
      logo: { src: "./src/assets/logo.svg", alt: "" },
      favicon: "/favicon.svg",
      head: [
        {
          tag: "meta",
          attrs: {
            property: "og:image",
            content: "https://raw.githubusercontent.com/mgl/rdu/main/assets/browser.png",
          },
        },
      ],
      social: [
        { icon: "github", label: "GitHub", href: "https://github.com/mgl/rdu" },
      ],
      editLink: { baseUrl: "https://github.com/mgl/rdu/edit/main/docs/" },
      customCss: [
        "@fontsource-variable/inter/wght.css",
        "@fontsource-variable/jetbrains-mono/wght.css",
        "./src/styles/theme.css",
      ],
      expressiveCode: {
        themes: ["github-dark-default", "github-light-default"],
        styleOverrides: { borderRadius: "0.5rem", frames: { shadowColor: "transparent" } },
      },
      sidebar: [
        {
          label: "Start here",
          items: ["installation", "quick-start"],
        },
        {
          label: "Guides",
          items: [
            "guides/browser",
            "guides/web",
            "guides/deleting",
            "guides/sizes",
            "guides/filters",
            "guides/reports",
          ],
        },
        {
          label: "Reference",
          items: ["reference/options", "benchmarks"],
        },
      ],
      plugins: [starlightLinksValidator()],
    }),
  ],
});
