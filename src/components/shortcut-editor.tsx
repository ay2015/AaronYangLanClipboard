import { useState, type KeyboardEvent } from "react"
import { Keyboard, Mouse } from "lucide-react"
import { Button } from "@/components/ui/button"
import { Label } from "@/components/ui/label"
import { Input } from "@/components/ui/input"
import { Switch } from "@/components/ui/switch"
import { displayKey, type ShortcutStatus } from "@/lib/api"

export function Keys({ shortcut, mac }: { shortcut: string; mac: boolean }) {
  return (
    <span className="inline-flex flex-wrap items-center gap-1 text-xs font-medium" aria-label={displayKey(shortcut, mac).join(" + ")}>
      {displayKey(shortcut, mac).map((key) => (
        <kbd key={key} className="rounded border bg-card px-1.5 py-0.5 text-muted-foreground" aria-hidden>{key}</kbd>
      ))}
    </span>
  )
}

function Recorder({ value, label, mac, onChange, disabled }: {
  value: string
  label: string
  mac: boolean
  onChange: (value: string) => void
  disabled: boolean
}) {
  const [recording, setRecording] = useState(false)
  function handleKey(event: KeyboardEvent<HTMLButtonElement>) {
    if (!recording || event.key === "Tab") return
    event.preventDefault()
    event.stopPropagation()
    if (event.key === "Escape") {
      setRecording(false)
      return
    }
    if (event.repeat || !(event.ctrlKey || event.altKey || event.metaKey)) return
    let key = event.code
    if (/^Key[A-Z]$|^Digit[0-9]$/.test(key)) key = key.replace(/^Key|^Digit/, "")
    else if (!/^F([1-9]|1[0-9]|2[0-4])$/.test(key) && !/^Arrow(Up|Down|Left|Right)$/.test(key)) return
    onChange([
      event.ctrlKey && "Ctrl", event.metaKey && "Super", event.altKey && "Alt", event.shiftKey && "Shift", key,
    ].filter(Boolean).join("+"))
    setRecording(false)
  }
  return (
    <Button type="button" variant="outline" disabled={disabled} onKeyDown={handleKey}
      onBlur={() => setRecording(false)} onClick={() => setRecording(true)}
      className="min-h-11 w-fit px-3" aria-label={`录入${label}`}>
      {recording ? <span className="text-primary">按下组合键 · Esc 取消</span> : <Keys shortcut={value} mac={mac} />}
    </Button>
  )
}

export function ShortcutEditor({ status, mac, busy, save, saveGesture }: {
  status: ShortcutStatus
  mac: boolean
  busy: boolean
  save: (copy: string, paste: string) => Promise<boolean>
  saveGesture: (enabled: boolean, holdMs: number) => Promise<boolean>
}) {
  const [copy, setCopy] = useState<string>()
  const [paste, setPaste] = useState<string>()
  const [seconds, setSeconds] = useState<string>()
  const prefs = status.preferences
  const holdTime = seconds ?? String(prefs.holdMs / 1000)
  const delayIsValid = Number(holdTime) >= 0.5 && Number(holdTime) <= 5
  return (
    <div className="grid gap-5">
      <section className="rounded-xl border bg-card shadow-xs">
        <div className="flex items-center gap-3 border-b px-5 py-4">
          <Keyboard size={21} className="text-primary" />
          <h2 className="font-semibold">全局快捷键</h2>
        </div>
        <div className="divide-y px-5">
          {([
            { title: "局域网复制", key: copy ?? prefs.copyKey, change: setCopy, registered: status.copyRegistered,
              help: "发布到当前小组，优先复制选中的内容。" },
            { title: "局域网粘贴", key: paste ?? prefs.pasteKey, change: setPaste, registered: status.pasteRegistered,
              help: "取用最新共享内容，并尝试粘贴到当前窗口。" },
          ] as const).map((input) => (
            <div key={input.title} className="flex flex-wrap items-center justify-between gap-3 py-4">
              <div>
                <div className="flex items-center gap-2 text-sm font-medium">
                  {input.title}
                  <span className={`text-xs ${input.registered ? "text-emerald-700" : "text-amber-800"}`}>
                    {input.registered ? "已注册" : "未注册"}
                  </span>
                </div>
                <p className="mt-1 text-sm text-muted-foreground">{input.help}</p>
              </div>
              <Recorder value={input.key} label={input.title} mac={mac} onChange={input.change}
                disabled={!status.available || busy} />
            </div>
          ))}
        </div>
        <div className="flex flex-wrap items-center justify-between gap-3 border-t px-5 py-4">
          <p className="max-w-md text-sm text-muted-foreground">{status.warning ?? "点击组合键即可重新录入。"}</p>
          <Button disabled={!status.available || busy} className="min-h-11" onClick={async () => {
            if (await save(copy ?? prefs.copyKey, paste ?? prefs.pasteKey)) {
              setCopy(undefined)
              setPaste(undefined)
            }
          }}>保存快捷键</Button>
        </div>
      </section>

      <section className="rounded-xl border bg-card shadow-xs">
        <div className="flex items-center gap-3 border-b px-5 py-4">
          <Mouse size={21} className="text-primary" />
          <h2 className="font-semibold">右键长按</h2>
        </div>
        <div className="flex items-center justify-between gap-4 px-5 pt-4">
          <div>
            <Label htmlFor="enable-gesture">打开快捷操作菜单</Label>
            <p className="mt-2 text-sm text-muted-foreground">
              {status.gestureAvailable ? "长按鼠标右键，打开发布和取用菜单。" : "当前桌面环境请使用托盘或窗口按钮。"}
            </p>
          </div>
          <Switch id="enable-gesture" checked={prefs.gestureEnabled} disabled={!status.gestureAvailable || busy}
            onCheckedChange={(checked) => {
              void saveGesture(checked, delayIsValid ? Math.round(Number(holdTime) * 1000) : prefs.holdMs)
            }} />
        </div>
        <form className="flex flex-wrap items-center gap-3 px-5 py-4" onSubmit={async (event) => {
          event.preventDefault()
          if (delayIsValid && await saveGesture(prefs.gestureEnabled, Math.round(Number(holdTime) * 1000))) setSeconds(undefined)
        }}>
          <Label htmlFor="hold-seconds">长按时间</Label>
          <Input id="hold-seconds" className="h-11 w-23" type="number" min={0.5} max={5} step={0.1}
            value={holdTime} disabled={!status.gestureAvailable || busy} onChange={(event) => setSeconds(event.target.value)} />
          <span className="text-sm text-muted-foreground">秒</span>
          <Button type="submit" variant="outline" className="min-h-11" disabled={!status.gestureAvailable || busy || !delayIsValid}>
            保存时间
          </Button>
        </form>
      </section>
    </div>
  )
}
