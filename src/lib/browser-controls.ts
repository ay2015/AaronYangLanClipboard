export function suppressBrowserControls() {
  const browserKeys = new Set(["f", "g", "p", "r", "u", "l", "o", "n", "t", "w", "j", "d", "s", "+", "=", "-", "0"])
  document.addEventListener("contextmenu", (event) => event.preventDefault(), { capture: true })
  document.addEventListener("keydown", (event) => {
    const key = event.key.toLowerCase()
    const browserShortcut =
      ["f3", "f5", "f12", "browserback", "browserforward", "browsersearch", "contextmenu"].includes(key) ||
      (event.shiftKey && key === "f10") ||
      (event.altKey && !event.ctrlKey && !event.metaKey && (key === "arrowleft" || key === "arrowright")) ||
      ((event.ctrlKey || event.metaKey) && (
        browserKeys.has(key) ||
        (event.shiftKey && ["i", "c", "delete"].includes(key))
      ))
    if (browserShortcut) event.preventDefault()
  }, { capture: true })
  document.addEventListener("wheel", (event) => {
    if (event.ctrlKey || event.metaKey) event.preventDefault()
  }, { capture: true, passive: false })
}
