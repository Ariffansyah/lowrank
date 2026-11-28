import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import "@fontsource/ibm-plex-sans/400.css";
import "@fontsource/ibm-plex-sans/500.css";
import "@fontsource/ibm-plex-sans/600.css";
import "@fontsource/jetbrains-mono/400.css";
import "@fontsource/jetbrains-mono/600.css";
import "./styles.css";
import { Hud } from "./hud";
import { Companion } from "./companion";

const overlay = getCurrentWebviewWindow().label === "overlay";
document.body.classList.add(overlay ? "overlay" : "companion");

createRoot(document.getElementById("root")!).render(
  <StrictMode>{overlay ? <Hud /> : <Companion />}</StrictMode>,
);
