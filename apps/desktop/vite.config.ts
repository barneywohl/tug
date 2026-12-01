import { defineConfig } from "vite";
import { fileURLToPath } from "node:url";
import react from "@vitejs/plugin-react";

const rendererDir = fileURLToPath(new URL("./src/", import.meta.url)).replace(/\\/g, "/");
const custodyInvoke = fileURLToPath(new URL("./src/conductor/custody-invoke.ts", import.meta.url));
const normalizedCustodyInvoke = custodyInvoke.replace(/\\/g, "/");

export default defineConfig({
  plugins: [react(), {
    name: "tug-native-credential-custody",
    enforce: "pre",
    resolveId(id, importer) {
      if (id === "@tauri-apps/api/core" && importer && importer.replace(/\\/g, "/") !== normalizedCustodyInvoke &&
          importer.replace(/\\/g, "/").startsWith(rendererDir)) return custodyInvoke;
    },
  }],
  define: {
    __HB_REVIEW_HOOKS__: false,
    __HB_EGRESS_GATE__: false,
    __HB_EGRESS_GATE_TAG__: JSON.stringify("community"),
    __HB_SIMPLE_APP__: false,
    __HB_ONE_MINUTE__: false,
    __CLUSTER_PROTO__: false,
  },
  clearScreen: false,
  server: { port: 1620, strictPort: true },
  build: { target: "es2021", sourcemap: false },
});
