import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import "@fontsource/ibm-plex-sans/400.css";
import "@fontsource/ibm-plex-sans/500.css";
import "@fontsource/ibm-plex-sans/600.css";
import "@fontsource/jetbrains-mono/400.css";
import "@fontsource/jetbrains-mono/600.css";
import "./styles.css";
import { GridHud, InvokerHud, ItemsHud, MainHud } from "./hud";
import { Companion } from "./companion";

const label = getCurrentWebviewWindow().label;
document.body.classList.add(label === "main" ? "companion" : "overlay");

const page =
  label === "main" ? (
    <Companion />
  ) : label === "items" ? (
    <ItemsHud />
  ) : label === "invoker" ? (
    <InvokerHud />
  ) : label === "grid" ? (
    <GridHud />
  ) : (
    <MainHud />
  );

createRoot(document.getElementById("root")!).render(<StrictMode>{page}</StrictMode>);
