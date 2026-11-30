import React from "react";
import ReactDOM from "react-dom/client";
import "@/styles.css";
import { activateOnClick } from "@/lib/api";
import { Settings } from "./Settings";

activateOnClick();

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <Settings />
  </React.StrictMode>,
);
