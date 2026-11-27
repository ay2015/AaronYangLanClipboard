import { StrictMode } from "react"
import { createRoot } from "react-dom/client"
import { App } from "./App"
import { suppressBrowserControls } from "./lib/browser-controls"
import "./index.css"

suppressBrowserControls()

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
)
