import { useCallback, useEffect, useRef, useState } from "react"
import { invoke } from "@tauri-apps/api/core"
import { listen } from "@tauri-apps/api/event"
import { Archive, CalendarDays, Check, Copy, Download, ExternalLink, File, Folder, Image, ListChecks, RefreshCw, Share2, Text, Trash2 } from "lucide-react"
import { Button } from "@/components/ui/button"
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog"
import { Input } from "@/components/ui/input"
import { formatBytes, type Feedback, type HistoryDeletion, type HistoryEntry, type Item } from "@/lib/api"
import { cn } from "@/lib/utils"

const kinds = { all: "全部", text: "文本", image: "图片", files: "文件" } as const
const periods = { all: "不限日期", today: "今天", week: "近 7 天", month: "近 30 天", custom: "自选日期" } as const
const pageSize = 30
const stamp = new Intl.DateTimeFormat("zh-CN", { dateStyle: "medium", timeStyle: "medium" })

function dateBounds(period: keyof typeof periods, start: string, end: string) {
  if (period === "all") return [-Infinity, Infinity]
  const from = new Date()
  from.setHours(0, 0, 0, 0)
  if (period === "custom") {
    const last = end ? new Date(end + "T00:00:00") : null
    last?.setDate(last.getDate() + 1)
    return [start ? new Date(start + "T00:00:00").getTime() : -Infinity, last?.getTime() ?? Infinity]
  }
  const tomorrow = new Date(from)
  tomorrow.setDate(from.getDate() + 1)
  from.setDate(from.getDate() - ({ today: 0, week: 6, month: 29 })[period])
  return [from.getTime(), tomorrow.getTime()]
}

type FileAction = "install" | "save" | "open" | "share"
type Removal = { scope: "all" } | { scope: "entries"; entries: HistoryEntry[] }

export function HistoryPanel({ android, feedback }: { android: boolean; feedback: (value: Feedback) => void }) {
  const [entries, setEntries] = useState<HistoryEntry[]>()
  const [error, setError] = useState("")
  const [kind, setKind] = useState<keyof typeof kinds>("all")
  const [period, setPeriod] = useState<keyof typeof periods>("all")
  const [start, setStart] = useState("")
  const [end, setEnd] = useState("")
  const [limit, setLimit] = useState(pageSize)
  const [managing, setManaging] = useState(false)
  const [selected, setSelected] = useState<Set<string>>(new Set())
  const [removal, setRemoval] = useState<Removal | null>(null)
  const [busy, setBusy] = useState(false)
  const refreshRequest = useRef(0)

  const refresh = useCallback(async () => {
    const request = ++refreshRequest.current
    setError("")
    try {
      const next = await invoke<HistoryEntry[]>("clipboard_history")
      if (request === refreshRequest.current) setEntries(next)
    } catch (error) {
      if (request === refreshRequest.current) setError(String(error))
    }
  }, [])

  useEffect(() => {
    void refresh()
    const subscription = listen("clipboard-history-changed", () => void refresh())
    return () => {
      refreshRequest.current += 1
      void subscription.then((unsubscribe) => unsubscribe()).catch(() => {})
    }
  }, [refresh])

  const invalidRange = period === "custom" && start !== "" && end !== "" && start > end
  const [earliest, latest] = dateBounds(period, start, end)
  const filtered = invalidRange ? [] : (entries ?? []).filter(({ item, receivedAt }) =>
    receivedAt >= earliest && receivedAt < latest &&
    (kind === "all" || item.kind === kind || kind === "files" && item.kind === "folders"))
  const selection = filtered.filter((entry) => selected.has(entry.id))
  const clearing = removal?.scope === "all"
  const targets = removal?.scope === "all" ? entries ?? [] : removal?.entries ?? []
  const targetBytes = targets.reduce((total, entry) =>
    total + entry.item.parts.reduce((bytes, part) => bytes + part.bytes, 0), 0)
  const manageLabel = managing ? "完成管理" : "管理历史"
  const actionSize = android ? "icon" : "sm"
  const touchAction = android && "h-10 w-9 sm:w-10"

  function changeFilter(change: () => void) {
    change()
    setLimit(pageSize)
    setSelected(new Set())
  }

  function toggle(id: string) {
    setSelected((current) => {
      const next = new Set(current)
      if (!next.delete(id)) next.add(id)
      return next
    })
  }

  async function action(command: string, args: Record<string, unknown>) {
    setBusy(true)
    try {
      feedback({ message: await invoke<string>(command, args), error: false })
    } catch (error) {
      feedback({ message: String(error), error: true })
    } finally {
      setBusy(false)
    }
  }

  async function removeConfirmed() {
    if (!removal) return
    setBusy(true)
    try {
      const result = removal.scope === "all"
        ? await invoke<HistoryDeletion>("clear_clipboard_history")
        : await invoke<HistoryDeletion>("delete_clipboard_history", { ids: removal.entries.map(({ id }) => id) })
      await refresh()
      setSelected(new Set())
      setManaging(false)
      const messages = [`已${removal.scope === "all" ? "清空" : "删除"} ${result.removed} 条收取记录`]
      if (result.retainedCopies) messages.push(`${result.retainedCopies} 份副本仍供共享或其他记录使用`)
      if (result.pendingCleanup) messages.push("部分本地副本将在后台继续清理")
      feedback({ message: messages.join("。"), error: false })
    } catch (error) {
      feedback({ message: String(error), error: true })
    } finally {
      setRemoval(null)
      setBusy(false)
    }
  }

  return (
    <section className="grid min-w-0 gap-3">
      <div className="grid gap-3 rounded-xl border bg-card p-3 shadow-xs sm:p-4">
        <div className={cn("flex items-center justify-between", android ? "gap-1" : "flex-wrap gap-2")}>
          <div className={cn("flex gap-0.5 rounded-lg bg-muted p-1", android && "min-w-0 flex-1 sm:flex-none")}
            role="group" aria-label="内容类型">
            {(Object.keys(kinds) as (keyof typeof kinds)[]).map((name) => (
              <Button key={name} size="sm" variant="ghost" aria-pressed={kind === name}
                className={cn("min-h-9 sm:px-3.5", android ? "min-w-0 flex-1 shrink px-0.5 text-xs sm:flex-none sm:text-sm" : "px-2.5",
                  kind === name && "bg-card text-primary shadow-xs")}
                onClick={() => changeFilter(() => setKind(name))}>{kinds[name]}</Button>
            ))}
          </div>
          <div className={cn("ml-auto flex shrink-0 items-center", android ? "gap-0.5" : "flex-wrap gap-1")}>
            <Button variant="ghost" size="icon" className={cn(touchAction)} title="刷新收取历史" aria-label="刷新收取历史"
              disabled={busy} onClick={() => void refresh()}>
              <RefreshCw aria-hidden />
            </Button>
            <Button variant="outline" size={actionSize} className={cn(touchAction, android && managing && "bg-accent text-primary")}
              title={manageLabel} aria-label={manageLabel} aria-pressed={managing} disabled={busy || !entries?.length}
              onClick={() => { setManaging(!managing); setSelected(new Set()) }}>
              {android ? (managing ? <Check aria-hidden /> : <ListChecks aria-hidden />) : (managing ? "完成" : "管理")}
            </Button>
            <Button variant="ghost" size={actionSize} className={cn("text-destructive hover:text-destructive", touchAction)}
              title="清空历史" aria-label="清空历史" disabled={busy || !entries?.length} onClick={() => setRemoval({ scope: "all" })}>
              {android ? <Trash2 aria-hidden /> : "清空历史"}
            </Button>
          </div>
        </div>
        <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label="接收日期">
          <CalendarDays size={17} className="mr-0.5 text-muted-foreground" aria-hidden />
          {(Object.keys(periods) as (keyof typeof periods)[]).map((name) => (
            <Button key={name} size="sm" variant="ghost" aria-pressed={period === name}
              className={cn("min-h-9 rounded-full px-2.5 text-xs", period === name && "bg-accent text-accent-foreground")}
              onClick={() => changeFilter(() => setPeriod(name))}>{periods[name]}</Button>
          ))}
        </div>
        {period === "custom" && (
          <div className="grid grid-cols-2 gap-2.5">
            <label className="grid min-w-0 gap-1.5 text-xs text-muted-foreground">
              开始日期
              <Input type="date" value={start} onChange={(event) => changeFilter(() => setStart(event.target.value))} />
            </label>
            <label className="grid min-w-0 gap-1.5 text-xs text-muted-foreground">
              结束日期
              <Input type="date" value={end} onChange={(event) => changeFilter(() => setEnd(event.target.value))} />
            </label>
            {invalidRange && <p className="col-span-2 text-sm text-destructive" role="alert">结束日期应晚于或等于开始日期。</p>}
          </div>
        )}
      </div>

      {managing && (
        <div className="sticky top-0 z-10 flex flex-wrap items-center gap-2 rounded-lg border bg-card p-2 shadow-xs">
          <Button variant="ghost" size="sm" disabled={busy || filtered.length === 0}
            onClick={() => setSelected(selection.length === filtered.length ? new Set() : new Set(filtered.map(({ id }) => id)))}>
            {selection.length > 0 && selection.length === filtered.length ? "取消全选" : "全选筛选结果"}
          </Button>
          <span className="mr-auto text-xs text-muted-foreground">已选 {selection.length} 条</span>
          <Button variant="destructive" size="sm" disabled={busy || selection.length === 0}
            onClick={() => setRemoval({ scope: "entries", entries: selection })}>
            <Trash2 /> 删除所选
          </Button>
        </div>
      )}
      {error ? <p className="rounded-lg border bg-card p-4 text-sm text-destructive" role="alert">{error}</p> :
        !entries ? <p className="p-4 text-sm text-muted-foreground">正在读取历史记录…</p> :
        filtered.length === 0 && !invalidRange ? (
          <div className="grid justify-items-center gap-2 rounded-xl border bg-card px-4 py-10 text-center">
            <Archive size={24} className="text-muted-foreground" aria-hidden />
            <h2 className="font-medium">{entries.length ? "此筛选范围内没有记录" : "还没有收取记录"}</h2>
            {!entries.length && <p className="text-sm text-muted-foreground">在工作台取用小组内容后，会在这里保留一份。</p>}
          </div>
        ) : (
          <ul className="grid gap-2.5" aria-label="收取历史">
            {filtered.slice(0, limit).map((entry) => (
              <HistoryRow key={entry.id} entry={entry} android={android} busy={busy} managing={managing}
                checked={selected.has(entry.id)} toggle={() => toggle(entry.id)}
                copy={() => void action("copy_history", { id: entry.id })}
                remove={() => setRemoval({ scope: "entries", entries: [entry] })}
                fileAction={(index, name) => void action("history_file_action", { id: entry.id, index, action: name })} />
            ))}
          </ul>
        )}
      {filtered.length > limit && <Button variant="outline" onClick={() => setLimit((current) => current + pageSize)}>显示更多</Button>}

      <Dialog open={removal !== null} onOpenChange={(open) => { if (!open && !busy) setRemoval(null) }}>
        {removal && <DialogContent>
          <DialogHeader>
            <DialogTitle>{clearing ? "清空全部收取历史？" : `删除 ${targets.length} 条收取记录？`}</DialogTitle>
            <DialogDescription>
              {clearing && `所有类型和日期共 ${targets.length} 条记录。`}
              内容合计 {formatBytes(targetBytes)}。应用会清理本机接收副本，小组正在共享的内容可再次取用。
            </DialogDescription>
          </DialogHeader>
          {!clearing && targets.length === 1 && (
            <p className="rounded-lg bg-muted px-3 py-2 text-sm break-all">{historyTitle(targets[0].item)}</p>
          )}
          <DialogFooter>
            <Button variant="outline" disabled={busy} onClick={() => setRemoval(null)}>取消</Button>
            <Button variant="destructive" disabled={busy} onClick={() => void removeConfirmed()}>
              {busy ? "正在清理…" : clearing ? "确认清空" : "确认删除"}
            </Button>
          </DialogFooter>
        </DialogContent>}
      </Dialog>
    </section>
  )
}

function HistoryRow({ entry, android, busy, managing, checked, toggle, copy, remove, fileAction }: {
  entry: HistoryEntry
  android: boolean
  busy: boolean
  managing: boolean
  checked: boolean
  toggle: () => void
  copy: () => void
  remove: () => void
  fileAction: (index: number, action: FileAction) => void
}) {
  const [expanded, setExpanded] = useState(false)
  const { item, receivedAt, publisher, groupName } = entry
  const files = item.kind === "files" || item.kind === "folders"
  const kind = item.kind === "folders" ? "files" : item.kind
  const first = item.parts[0]
  const markedApk = android && item.kind === "files" && item.parts.length === 1 && isApk(first.name)
  const Icon = item.kind === "folders" ? Folder : ({ text: Text, image: Image, files: File })[kind]
  const title = historyTitle(item)
  const size = formatBytes(item.parts.reduce((total, part) => total + part.bytes, 0))
  const touch = android ? "min-h-11" : undefined

  return (
    <li className={cn("grid gap-2.5 rounded-xl border bg-card p-3 shadow-xs sm:p-4", checked && "border-primary/45 bg-accent/30")}>
      <div className="flex min-w-0 items-start gap-2.5">
        {managing && <input type="checkbox" checked={checked} onChange={toggle} aria-label={"选择记录 " + title}
          className="mt-2 size-5 shrink-0 accent-primary" />}
        <div className="grid size-10 shrink-0 place-items-center rounded-lg bg-accent text-accent-foreground"><Icon size={19} aria-hidden /></div>
        <div className="min-w-0 flex-1">
          <div className="break-all font-medium">{title}</div>
          <div className="mt-1 flex flex-wrap gap-x-2 gap-y-0.5 text-xs text-muted-foreground">
            <span>{size}</span>
            {item.dimensions && <span>{item.dimensions.join(" × ")} px</span>}
            <time dateTime={new Date(receivedAt).toISOString()}>{stamp.format(receivedAt)}</time>
          </div>
          <p className="mt-1 break-all text-xs text-muted-foreground">来自 {publisher} · {groupName}</p>
        </div>
        {!managing && <Button variant="ghost" size="sm" className={cn("text-destructive hover:text-destructive", touch)}
          disabled={busy} aria-label={`删除 ${title}`} onClick={remove}><Trash2 /> 删除</Button>}
      </div>
      {item.kind === "text" && <p className="line-clamp-3 break-all whitespace-pre-wrap rounded-lg bg-muted/65 px-3 py-2 text-sm">{item.preview}</p>}
      {!managing && (
        <div className="flex flex-wrap gap-1.5">
          {markedApk && <Button size="sm" className={touch} disabled={busy} onClick={() => fileAction(0, "install")}><Download /> 安装 APK</Button>}
          {(!android || item.kind !== "folders") && <Button variant="outline" size="sm" className={touch} disabled={busy} onClick={copy}><Copy /> 复制</Button>}
          {android && item.kind !== "text" && item.parts.length === 1 && (
            <>
              {!markedApk && !first.folder && <Button variant="ghost" size="sm" className={touch} disabled={busy} onClick={() => fileAction(0, "open")}><ExternalLink /> 打开</Button>}
              {item.kind === "image" && <Button variant="ghost" size="sm" className={touch} disabled={busy} onClick={() => fileAction(0, "share")}><Share2 /> 分享</Button>}
              <Button variant="ghost" size="sm" className={touch} disabled={busy} onClick={() => fileAction(0, "save")}><Download /> 保存</Button>
            </>
          )}
          {files && item.parts.length > 1 && <Button variant="ghost" size="sm" aria-expanded={expanded}
            onClick={() => setExpanded(!expanded)}>{expanded ? "收起文件" : "查看文件"}</Button>}
        </div>
      )}
      {expanded && !managing && (
        <ul className="grid divide-y" aria-label="文件明细">
          {item.parts.map((part, index) => (
            <li key={index} className="flex flex-wrap items-center gap-2 py-2 text-sm">
              <span className="mr-auto min-w-0 break-all">{part.name} <span className="text-xs text-muted-foreground">{formatBytes(part.bytes)}</span></span>
              {android && !part.folder && isApk(part.name) && <Button variant="outline" size="sm" disabled={busy} onClick={() => fileAction(index, "install")}>安装 APK</Button>}
              {android && <Button variant="ghost" size="sm" disabled={busy} onClick={() => fileAction(index, "save")}>保存</Button>}
            </li>
          ))}
        </ul>
      )}
    </li>
  )
}

function historyTitle(item: Item) {
  if (item.kind === "files" || item.kind === "folders") {
    return item.parts.length === 1 ? item.parts[0].name : `${item.parts.length} 个文件或文件夹`
  }
  return item.kind === "image" ? "图片" : "文本"
}

function isApk(name: string) { return name.toLowerCase().endsWith(".apk") }
