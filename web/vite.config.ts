import { defineConfig } from "vite";

/** A server to work against, for example a development copy started with Docker. */
const server = process.env.RUSTERISK_DEV_SERVER ?? "http://localhost:8080";

export default defineConfig({
  build: {
    // The server sends a policy that allows only files of its own: nothing inside the page or the
    // styles, and no "data:" addresses.
    assetsInlineLimit: 0,
    modulePreload: { polyfill: false },
    // The server serves only these kinds of file: html, js, css, svg and woff2.
    sourcemap: false,
    // The licences of what ends up in these files, beside those of the fonts.
    license: { fileName: "licences/packages.md" },
  },
  server: {
    port: 5173,
    strictPort: true,
    proxy: {
      "/api": {
        target: server,
        // The server accepts changes only from its own address.
        configure: (proxy) => {
          proxy.on("proxyReq", (request) => {
            if (request.getHeader("origin")) request.setHeader("origin", server);
          });
        },
      },
    },
  },
});
