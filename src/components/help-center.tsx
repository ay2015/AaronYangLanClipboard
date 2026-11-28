import { useState } from "react"
import { ArrowRight, BookOpen } from "lucide-react"
import { Button } from "@/components/ui/button"
import { androidHelp, helpCategories, type HelpAction } from "@/lib/help"
import { cn } from "@/lib/utils"

export function HelpCenter({ onAction, deviceReady, android }: {
  onAction: (action: HelpAction) => void
  deviceReady: boolean
  android: boolean
}) {
  const [topic, setTopic] = useState(android ? androidHelp : helpCategories[0].topics[0])
  const categories = android ? helpCategories.map((category, index) => ({
    ...category,
    topics: index === 0 ? [androidHelp, ...category.topics.filter((entry) => entry.id !== "shortcuts")] : category.topics,
  })) : helpCategories
  const SectionList = topic.ordered ? "ol" : "ul"
  const action = topic.action

  return (
    <div className="grid items-start gap-4 md:grid-cols-[minmax(10.75rem,1fr)_minmax(0,3fr)] md:gap-5">
      <nav aria-label="帮助目录" className="min-w-0 space-y-4 rounded-xl border bg-card p-3 shadow-xs md:sticky md:top-6">
        {categories.map((category) => (
          <section key={category.title}>
            <h2 className="px-2.5 pt-1 pb-1.5 text-xs font-semibold text-muted-foreground">{category.title}</h2>
            <ul className="flex flex-wrap gap-1 md:flex-col">
              {category.topics.map((entry) => (
                <li key={entry.id} className="min-w-0">
                  <button type="button" aria-current={topic.id === entry.id ? "true" : undefined}
                    onClick={() => setTopic(entry)}
                    className={cn(
                      "flex min-h-10 w-full items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-sm transition-colors",
                      topic.id === entry.id
                        ? "bg-accent font-semibold text-accent-foreground"
                        : "text-muted-foreground hover:bg-muted hover:text-foreground",
                    )}>
                    {entry.title}
                  </button>
                </li>
              ))}
            </ul>
          </section>
        ))}
      </nav>
      <article aria-labelledby="help-article-title" className="min-w-0 rounded-xl border bg-card shadow-xs">
        <header className="border-b px-5 py-5 sm:px-6">
          <div className="flex items-center gap-2.5">
            <BookOpen size={20} className="shrink-0 text-primary" aria-hidden />
            <h2 id="help-article-title" className="text-xl leading-snug font-semibold tracking-tight">{topic.title}</h2>
          </div>
          <p className="mt-2 text-sm leading-relaxed text-muted-foreground">{topic.summary}</p>
        </header>
        <SectionList className="divide-y px-5 sm:px-6">
          {topic.sections.map((section, index) => (
            <li key={section.title} className="flex items-start gap-3 py-4">
              {topic.ordered && (
                <span aria-hidden className="grid size-7 shrink-0 place-items-center rounded-full bg-accent text-xs font-semibold text-accent-foreground">
                  {index + 1}
                </span>
              )}
              <div className="min-w-0">
                <h3 className="text-sm leading-7 font-semibold">{section.title}</h3>
                <p className="text-sm leading-relaxed text-muted-foreground">{section.text}</p>
              </div>
            </li>
          ))}
        </SectionList>
        {action && (
          <footer className="border-t px-5 py-3 sm:px-6">
            <Button type="button" variant="outline" className="min-h-11 text-primary"
              disabled={action.target === "device-name" && !deviceReady}
              onClick={() => onAction(action.target)}>
              {action.label} <ArrowRight aria-hidden />
            </Button>
          </footer>
        )}
      </article>
    </div>
  )
}
