import { defineConfig } from "vitest/config";
import { readFileSync } from "node:fs";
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
    __TUG_COMMUNITY_LICENSE__: JSON.stringify(readFileSync(new URL("../../LICENSE", import.meta.url), "utf8")),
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
  test: {
    coverage: {
      reporter: ["text"],
      include: ["src/file-chat/useFiles.ts", "src/w2/discovery-search.ts", "src/w3/resumeChatEngine.ts"],
      thresholds: {
        "src/file-chat/useFiles.ts": { statements: 55, branches: 70, functions: 40, lines: 55 },
        "src/w2/discovery-search.ts": { statements: 85, branches: 80, functions: 70, lines: 85 },
        "src/w3/resumeChatEngine.ts": { statements: 98, branches: 90, functions: 98, lines: 98 },
      },
    },
  },
});
