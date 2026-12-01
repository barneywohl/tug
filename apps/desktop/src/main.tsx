import "./conductor/custody-bootstrap";
import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import "./styles/hb-tokens.css";
import "./styles/app.css";
import "./styles/w3w4.css";
import "./styles/convergence.css";
import "./styles/brand.css";
import "./styles/a11y.css";
import "./styles/download-polish.css";
import "./styles/desktop024.css";
import "./styles/simple-app.css";
import "./styles/desktop-settings-polish.css";
import "./styles/desktop-theme.css";
import "./styles/desktop-discover.css";
import "./styles/desktop-layout.css";
import "./styles/unified-craft.css";
import "./visuals/visuals.css";
import "./shell/app-shell.css";
import "./shell/component-chrome.css";
import "./shell/tug-finish.css";
import "./styles/controls.css";
import "./community/shell.css";
import { applyAppearance } from "./lib/appearance";
import { installA11yPrefs } from "./lib/a11y-install";
import { uxPolishOn } from "./ux-polish/flag";
import "./ux-polish/finetune.css";
import "./styles/tug-buttons.css";

// Native window truth (macOS): the overlay title bar puts the traffic lights on
// the page, so the page reserves the strip and offers it as the drag region;
// WebKit's own context menu ("Reload") never shows on app chrome; the document
// itself never rubber-bands. Review renders in a plain browser keep web behaviour.
installA11yPrefs();
// tug-ux-finetune-op14: layout polish in ux-polish/finetune.css applies only under this attribute (flag default off).
if (uxPolishOn()) document.documentElement.dataset.uxPolish = "1118";
applyAppearance();

const isNative = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
if (isNative) {
  const root = document.documentElement;
  root.classList.add("hb-native");
  if (navigator.userAgent.includes("Mac")) root.classList.add("hb-mac");
  if (navigator.userAgent.includes("Windows")) root.classList.add("hb-win");
  const strip = document.createElement("div");
  strip.className = "titlebar-drag";
  strip.setAttribute("data-tauri-drag-region", "");
  document.body.prepend(strip);
  document.addEventListener("contextmenu", (e) => {
    const t = e.target as HTMLElement | null;
    const editable = !!t?.closest("input, textarea, [contenteditable=\"true\"]");
    const selection = (window.getSelection()?.toString() ?? "").length > 0;
    if (!editable && !selection) e.preventDefault();
  });
}

const render = () => ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
render();
