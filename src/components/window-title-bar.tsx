import { useEffect, useState } from "react"
import { isTauri } from "@tauri-apps/api/core"
import { getCurrentWindow } from "@tauri-apps/api/window"
import { Copy, Minus, Square, X } from "lucide-react"
import { Badge } from "@/components/ui/badge"
import { cn } from "@/lib/utils"

type WindowAction = "minimize" | "toggleMaximize" | "close"

const controlClass = "grid h-10 w-11 place-items-center rounded-md text-muted-foreground transition-colors hover:bg-[#e1e7f2] hover:text-foreground focus-visible:outline-2 focus-visible:outline-primary"

export function AppVersion({ version }: { version?: string }) {
  if (!version) return null

  return (
    <Badge variant="outline" className="pointer-events-none bg-card text-muted-foreground tabular-nums">
      <span className="sr-only">当前版本 </span>
      v{version}
    </Badge>
  )
}

export function WindowTitleBar({ icon, version, onError }: { icon: string; version?: string; onError: (error: unknown) => void }) {
  const [nativeWindow] = useState(() => isTauri() ? getCurrentWindow() : null)
  const [maximized, setMaximized] = useState(false)

  useEffect(() => {
    if (!nativeWindow) return
    let active = true
    const update = () => {
      void nativeWindow.isMaximized().then((value) => {
        if (active) setMaximized(value)
      }).catch(() => {})
    }
    const subscription = nativeWindow.onResized(update)
    update()
    return () => {
      active = false
      void subscription.then((unlisten) => unlisten()).catch(() => {})
    }
  }, [nativeWindow])

  function operate(action: WindowAction) {
    if (!nativeWindow) return
    void nativeWindow[action]().then(async () => {
      if (action === "toggleMaximize") setMaximized(await nativeWindow.isMaximized())
    }).catch(onError)
  }

  const resizeLabel = maximized ? "还原窗口" : "最大化"
  const ResizeIcon = maximized ? Copy : Square

  return (
    <header className="z-30 flex h-12 shrink-0 select-none items-center border-b border-[#dbe2ee] bg-[#f0f3f9]">
      <div data-tauri-drag-region="" className="flex h-full min-w-0 flex-1 items-center gap-2.5 pl-4 sm:pl-5">
        <img src={icon} alt="" className="pointer-events-none size-6 shrink-0 object-contain" draggable={false} />
        <span className="pointer-events-none min-w-0 truncate text-sm font-semibold tracking-tight">合肥庐阳区杨洋工具箱</span>
        <AppVersion version={version} />
        <span className="pointer-events-none hidden shrink-0 border-l border-[#d4dce9] pl-2.5 text-xs text-muted-foreground sm:block">局域网剪贴板</span>
      </div>
      {nativeWindow && (
        <div role="group" aria-label="窗口操作" className="flex shrink-0 gap-0.5 pr-1">
          <button type="button" className={controlClass} aria-label="最小化" title="最小化" onClick={() => operate("minimize")}>
            <Minus size={17} strokeWidth={1.8} aria-hidden />
          </button>
          <button type="button" className={controlClass} aria-label={resizeLabel} title={resizeLabel} onClick={() => operate("toggleMaximize")}>
            <ResizeIcon size={15} strokeWidth={1.8} aria-hidden />
          </button>
          <button type="button" className={cn(controlClass, "hover:bg-[#cc3343] hover:text-white")} aria-label="关闭窗口" title="关闭窗口" onClick={() => operate("close")}>
            <X size={17} strokeWidth={1.8} aria-hidden />
          </button>
        </div>
      )}
    </header>
  )
}
