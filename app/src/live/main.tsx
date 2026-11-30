import React from "react";
import ReactDOM from "react-dom/client";
import "@/styles.css";
import { activateOnClick } from "@/lib/api";
import { Live } from "./Live";

activateOnClick();

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <Live />
  </React.StrictMode>,
);
