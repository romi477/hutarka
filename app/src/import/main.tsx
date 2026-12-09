import React from "react";
import ReactDOM from "react-dom/client";
import "@/styles.css";
import { activateOnClick } from "@/lib/api";
import { Import } from "./Import";

activateOnClick();

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <Import />
  </React.StrictMode>,
);
