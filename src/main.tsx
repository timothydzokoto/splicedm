import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { MiniWindow } from "./components/MiniWindow";

const isMiniView =
  typeof window !== "undefined" &&
  new URLSearchParams(window.location.search).get("view") === "mini";

const rootEl = document.getElementById("root");
if (rootEl) {
  ReactDOM.createRoot(rootEl).render(
    <React.StrictMode>{isMiniView ? <MiniWindow /> : <App />}</React.StrictMode>,
  );
}
