import React from "react";
import ReactDOM from "react-dom/client";
import "@/styles.css";
import { activateOnClick } from "@/lib/api";
import { History } from "./History";

activateOnClick();

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <History />
  </React.StrictMode>,
);
