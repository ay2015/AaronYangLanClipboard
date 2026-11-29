import { useEffect, useState } from "react"
import { invoke } from "@tauri-apps/api/core"
import { Settings2 } from "lucide-react"
import { Label } from "@/components/ui/label"
import { Switch } from "@/components/ui/switch"

export function AutostartSettings() {
  const [enabled, setEnabled] = useState<boolean>()
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState("")

  useEffect(() => {
    let active = true
    void invoke<boolean>("autostart_enabled").then((value) => {
      if (active) setEnabled(value)
    }).catch((reason) => {
      if (active) setError(String(reason))
    })
    return () => { active = false }
  }, [])

  async function change(checked: boolean) {
    setSaving(true)
    setError("")
    try {
      await invoke("set_autostart_enabled", { enabled: checked })
      setEnabled(checked)
    } catch (reason) {
      setError(String(reason))
    } finally {
      setSaving(false)
    }
  }

  return (
    <section className="rounded-xl border bg-card shadow-xs">
      <div className="flex items-center gap-3 border-b px-5 py-4">
        <Settings2 size={21} className="text-primary" aria-hidden />
        <h2 className="font-semibold">系统</h2>
      </div>
      <div className="flex items-center justify-between gap-4 px-5 py-4">
        <div>
          <Label htmlFor="enable-autostart">开机自启动</Label>
          <p id="autostart-help" className="mt-2 text-sm text-muted-foreground">登录 Windows 后在系统托盘启动工具箱。</p>
          {error && <p role="alert" className="mt-2 text-sm text-destructive">{error}</p>}
        </div>
        <Switch id="enable-autostart" aria-describedby="autostart-help" checked={enabled ?? false}
          disabled={enabled === undefined || saving} onCheckedChange={(checked) => void change(checked)} />
      </div>
    </section>
  )
}
