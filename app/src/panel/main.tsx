import React from "react";
import ReactDOM from "react-dom/client";
import "@/styles.css";
import { Panel } from "./Panel";

// The panel window is transparent: only the card is drawn.
document.documentElement.style.background = "transparent";
document.body.style.background = "transparent";

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <Panel />
  </React.StrictMode>,
);
