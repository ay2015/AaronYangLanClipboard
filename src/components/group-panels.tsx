import { useId } from "react"
import { ArrowLeftRight, ArrowRight, Lock, Network, Pencil, Plus, Radio, Settings2 } from "lucide-react"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Label } from "@/components/ui/label"
import { Switch } from "@/components/ui/switch"
import { DeviceIcon } from "@/components/workspace-panels"
import { groupModes, platformName, type Device, type GroupMode, type GroupSummary, type NearbyGroup, type Workspace } from "@/lib/api"
import { cn } from "@/lib/utils"

export function GroupModeChoices({ mode, change, disabled, name }: {
  mode: GroupMode
  change: (mode: GroupMode) => void
  disabled: boolean
  name?: string
}) {
  const id = useId()
  const modes: GroupMode[] = ["free", "mainDevice"]
  return (
    <fieldset disabled={disabled} className="min-w-0">
      <legend className="mb-2 text-sm font-medium">小组模式</legend>
      <div className="grid gap-2 sm:grid-cols-2">
        {modes.map((value) => (
          <label key={value} className={cn(
            "flex min-h-15 min-w-0 cursor-pointer items-start gap-2.5 rounded-lg border p-3 transition-colors focus-within:outline-2 focus-within:outline-ring",
            value === mode ? "border-primary/45 bg-accent text-accent-foreground" : "bg-card hover:bg-muted",
            disabled && "cursor-default opacity-70",
          )}>
            <input type="radio" name={name ?? id} value={value} checked={mode === value}
              onChange={() => change(value)} className="mt-0.5 size-4 shrink-0 accent-primary" />
            <span>
              <span className="block text-sm font-medium">{groupModes[value].title}</span>
              <span className="mt-1 block text-xs leading-relaxed text-muted-foreground">{groupModes[value].description}</span>
            </span>
          </label>
        ))}
      </div>
    </fieldset>
  )
}

export function MyGroups({ groups, active, busy, create, rename, select }: {
  groups: GroupSummary[]
  active?: string
  busy: boolean
  create: () => void
  rename: (group: GroupSummary) => void
  select: (id: string) => void
}) {
  return (
    <section className="overflow-hidden rounded-xl border bg-card shadow-xs">
      <div className="flex flex-wrap items-center justify-between gap-3 border-b px-5 py-4">
        <h2 className="flex items-center gap-2.5 font-semibold"><Network size={19} className="text-primary" /> 我的小组</h2>
        <Button className="min-h-11" disabled={busy} onClick={create}><Plus /> 创建小组</Button>
      </div>
      {groups.length ? (
        <ul className="divide-y">
          {groups.map((group) => (
            <li key={group.id} className={cn("flex items-center justify-between gap-3 px-5 py-3", group.id === active && "bg-[#f2f6ff]")}>
              <div className="flex min-w-0 items-center gap-1.5 sm:gap-2.5">
                <div className="min-w-0">
                  <p className="truncate text-sm font-semibold" title={group.name}>{group.name}</p>
                  <p className="mt-1 text-xs text-muted-foreground">{groupModes[group.mode].title} · {group.isMain ? groupModes[group.mode].authority : groupModes[group.mode].member}</p>
                </div>
                {group.isMain && (
                  <Button type="button" variant="ghost" size="sm" className="min-h-11 min-w-11 shrink-0 px-2 text-muted-foreground"
                    disabled={busy} title="改名" aria-label={`修改小组名称 ${group.name}`} onClick={() => rename(group)}>
                    <Pencil aria-hidden /> <span className="hidden sm:inline">改名</span>
                  </Button>
                )}
              </div>
              {group.id === active ? (
                <Badge className="shrink-0 bg-accent text-accent-foreground" variant="secondary">当前小组</Badge>
              ) : (
                <Button variant="outline" className="min-h-11 shrink-0" disabled={busy}
                  aria-label={`切换到 ${group.name}`} onClick={() => select(group.id)}>切换到此组 <ArrowRight /></Button>
              )}
            </li>
          ))}
        </ul>
      ) : (
        <p className="p-5 text-sm leading-relaxed text-muted-foreground">创建自己的小组，或加入附近开放的小组。</p>
      )}
    </section>
  )
}

export function NearbyGroups({ groups, active, busy, onJoin, manual }: {
  groups: NearbyGroup[]
  active: boolean
  busy: boolean
  onJoin: (group: NearbyGroup) => void
  manual: () => void
}) {
  return (
    <section className="self-start overflow-hidden rounded-xl border bg-card shadow-xs xl:row-span-2">
      <div className="flex flex-wrap items-center justify-between gap-2 border-b px-5 py-4">
        <h2 className="flex items-center gap-2.5 font-semibold"><Radio size={19} className="text-primary" /> 附近剪贴组</h2>
        <Button variant="ghost" className="min-h-10 text-primary" disabled={busy} onClick={manual}>按地址加入</Button>
      </div>
      {groups.length ? (
        <ul className="divide-y px-5">
          {groups.map((group) => (
            <li key={group.id + group.device.id} className="flex items-center justify-between gap-3 py-3">
              <div className="flex min-w-0 items-center gap-3">
                <span className="grid size-10 shrink-0 place-items-center rounded-lg bg-accent text-primary"><Network size={18} /></span>
                <div className="min-w-0">
                  <p className="truncate text-sm font-semibold" title={group.name}>{group.name}</p>
                  <p className="mt-1 truncate text-xs text-muted-foreground" title={group.device.name}>{group.device.name} · {groupModes[group.mode].title}{group.codeRequired && " · 需口令"}</p>
                </div>
              </div>
              <Button variant="outline" className="min-h-11 shrink-0" disabled={busy}
                aria-label={`加入 ${group.name}（${group.device.name}）`} onClick={() => onJoin(group)}>
                {group.codeRequired && <Lock />} 加入
              </Button>
            </li>
          ))}
        </ul>
      ) : (
        <p className="px-5 py-6 text-sm leading-relaxed text-muted-foreground">
          {active ? "暂未发现开放加入的小组。请确认两台设备在同一局域网，且小组已开放加入。" : "自动发现暂不可用，可以按地址加入。"}
        </p>
      )}
    </section>
  )
}

export function GroupPanel({ data, busy, changeMode, changeCode, changeOpen, request, cancel, toggle, leave, remove, allow }: {
  data: Workspace
  busy: boolean
  changeMode: (mode: GroupMode) => void
  changeCode: () => void
  changeOpen: (open: boolean, code: string) => void
  request: () => void
  cancel: () => void
  toggle: (enabled: boolean) => void
  leave: () => void
  remove: (device: Device) => void
  allow: (device: Device) => void
}) {
  const group = data.group
  if (!group) return null
  const main = group.leaderId === data.device.id
  const sharing = groupModes[group.mode]
  const admission = group.admission
  const devices = [...group.devices].sort((a, b) => (
    Number(b.id === group.leaderId) - Number(a.id === group.leaderId) || a.name.localeCompare(b.name, "zh-CN")
  ))
  return (
    <section className="overflow-hidden rounded-xl border bg-card shadow-xs">
      <header className="flex flex-wrap items-center justify-between gap-3 border-b px-5 py-4">
        <div className="min-w-0">
          <h2 className="truncate font-semibold" title={group.name}>{group.name}</h2>
          <p className="mt-1 text-xs text-muted-foreground">{devices.length} 台设备</p>
        </div>
        {!main && (
          <div className="flex flex-wrap gap-2">
            {data.outgoing ? (
              <Button variant="outline" className="min-h-11" disabled={busy} onClick={cancel}>取消接管申请</Button>
            ) : (
              <Button variant="outline" className="min-h-11" disabled={busy || !data.mainOnline || data.handingOff} onClick={request}>
                <ArrowLeftRight /> {group.mode === "free" ? "申请成为管理员" : "设为主设备"}
              </Button>
            )}
            <Button variant="ghost" className="min-h-11 text-destructive" disabled={busy || data.handingOff} onClick={leave}>退出小组</Button>
          </div>
        )}
      </header>
      <div className="border-b px-5 py-4">
        {main ? (
          <GroupModeChoices mode={group.mode} change={changeMode} disabled={busy || data.handingOff} />
        ) : (
          <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-sm">
            <Badge variant="secondary" className="bg-accent text-accent-foreground">{sharing.title}</Badge>
            <p className="text-muted-foreground">{sharing.description}</p>
          </div>
        )}
      </div>
      {admission && (
        <div className="flex flex-wrap items-center justify-between gap-3 border-b bg-[#fafbfe] px-5 py-4">
          <div className="min-w-0">
            <Label htmlFor="join-open">开放加入</Label>
            <p className="mt-1.5 text-xs leading-relaxed text-muted-foreground">
              {admission.open ? (admission.code ? "附近设备输入口令后可加入" : "附近设备可以直接加入") : "已暂停加入，现有成员可继续使用"}
            </p>
          </div>
          <div className="ml-auto flex items-center gap-3">
            <Button variant="outline" className="min-h-10" disabled={busy} onClick={changeCode}><Settings2 /> 设置口令</Button>
            <Switch id="join-open" checked={admission.open} disabled={busy} onCheckedChange={(open) => changeOpen(open, admission.code)} />
          </div>
        </div>
      )}
      <ul className="divide-y px-5">
        {devices.map((device) => {
          const local = device.id === data.device.id
          const leader = device.id === group.leaderId
          return (
            <li className="flex items-center justify-between gap-3 py-3" key={device.id}>
              <div className="flex min-w-0 items-center gap-3">
                <DeviceIcon local={local} className={leader ? "bg-accent text-primary" : undefined} />
                <div className="min-w-0">
                  <p className="truncate text-sm font-medium" title={device.name}>{device.name}{local && <span className="ml-2 text-xs font-normal text-muted-foreground">本机</span>}</p>
                  <p className="mt-0.5 text-xs text-muted-foreground">{platformName(device.platform)} · {device.online ? "在线" : leader ? "暂未连接" : "已加入"}</p>
                </div>
              </div>
              {leader && <Badge variant="secondary" className="bg-accent text-accent-foreground">{sharing.authority}</Badge>}
              {local && !main && <Badge variant="outline">{sharing.member}</Badge>}
              {main && !local && <Button variant="ghost" disabled={busy} className="min-h-10 text-destructive"
                aria-label={`移出 ${device.name}`} onClick={() => remove(device)}>移出</Button>}
            </li>
          )
        })}
      </ul>
      {main && group.blocked.length > 0 && (
        <details className="border-t px-5 py-3">
          <summary className="cursor-pointer py-2 text-sm text-muted-foreground">已移出的设备（{group.blocked.length}）</summary>
          <ul className="divide-y">
            {group.blocked.map((device) => (
              <li key={device.id} className="flex items-center justify-between gap-3 py-2 text-sm">
                <span className="min-w-0 truncate" title={device.name}>{device.name}</span>
                <Button variant="outline" disabled={busy} className="min-h-10 shrink-0" onClick={() => allow(device)}>允许重新加入</Button>
              </li>
            ))}
          </ul>
        </details>
      )}
      <div className="flex items-center justify-between gap-4 border-t bg-[#fafbfe] px-5 py-4">
        <div>
          <Label htmlFor="auto-handoff">允许组内设备自动接管</Label>
          <p className="mt-1.5 text-xs leading-relaxed text-muted-foreground">只在本机担任{sharing.authority}时生效。</p>
        </div>
        <Switch id="auto-handoff" checked={data.autoHandoff} onCheckedChange={toggle} disabled={busy} />
      </div>
    </section>
  )
}
