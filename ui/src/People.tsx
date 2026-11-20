// The people directory inside Intranet: People's employees as the server lets this reader see them (the connector
// with People is what gives it; without it the page says so and offers nothing else).

import { useQuery } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { api, isolate, t } from "@ferrum/client";
import { LoadFailed, PageHead, PageStack, StatePanel, useShellTitle } from "@ferrum/kit";

export interface Person {
  name: string | null;
  designation: string | null;
  department: string | null;
  branch: string | null;
  manager: string | null;
  email: string | null;
}

export interface Directory {
  available: boolean;
  people: Person[];
  truncated: boolean;
}

export const directoryKey = (q: string, department: string, branch: string) => ["intranet", "people", q, department, branch] as const;

/** The departments and places found in what came back, once each and in order. */
export const distinct = (people: Person[], field: "department" | "branch"): string[] => [...new Set(people.map((p) => p[field]).filter((v): v is string => !!v))].sort((a, b) => a.localeCompare(b));

export function PeopleRoute() {
  useShellTitle(t("People"));
  const [typed, setTyped] = useState("");
  const [q, setQ] = useState("");
  const [department, setDepartment] = useState("");
  const [branch, setBranch] = useState("");
  // Asks after a pause in typing, not at every key.
  useEffect(() => {
    const later = setTimeout(() => setQ(typed.trim()), 300);
    return () => clearTimeout(later);
  }, [typed]);
  const dir = useQuery({
    queryKey: directoryKey(q, department, branch),
    queryFn: ({ signal }) => api.get<Directory>("/api/app/intranet/people", { q: q || undefined, department: department || undefined, branch: branch || undefined }, signal),
    placeholderData: (prev) => prev,
  });
  const head = <PageHead title={t("People")} />;
  if (dir.isPending) return <PageStack>{head}<p role="status" className="text-sm text-muted-foreground">{t("Loading…")}</p></PageStack>;
  if (dir.isError) return <PageStack>{head}<LoadFailed error={dir.error} onRetry={() => void dir.refetch()} /></PageStack>;
  if (!dir.data.available) return <PageStack>{head}<StatePanel kind="empty" title={t("The directory needs People")} /></PageStack>;
  const people = dir.data.people;
  return (
    <PageStack>
      {head}
      <div className="flex flex-wrap gap-2">
        <label className="grid gap-1 text-sm">
          {t("Search by name")}
          <input className="rounded-md border border-input bg-background p-2" value={typed} maxLength={100} onChange={(e) => setTyped(e.target.value)} />
        </label>
        <label className="grid gap-1 text-sm">
          {t("Department")}
          <select className="rounded-md border border-input bg-background p-2" value={department} onChange={(e) => setDepartment(e.target.value)}>
            <option value="">{t("All")}</option>
            {distinct(people, "department").map((d) => <option key={d}>{d}</option>)}
          </select>
        </label>
        <label className="grid gap-1 text-sm">
          {t("Place")}
          <select className="rounded-md border border-input bg-background p-2" value={branch} onChange={(e) => setBranch(e.target.value)}>
            <option value="">{t("All")}</option>
            {distinct(people, "branch").map((d) => <option key={d}>{d}</option>)}
          </select>
        </label>
      </div>
      {people.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("No one matches")}</p>
      ) : (
        <ul className="grid gap-2">
          {people.map((p, i) => (
            <li key={`${p.email}-${i}`} className="card card-pad grid gap-0.5">
              <strong>{isolate(p.name ?? "")}</strong>
              <span className="text-sm text-muted-foreground">{isolate([p.designation, p.department, p.branch].filter(Boolean).join(" · "))}</span>
              {p.manager ? <span className="text-xs text-muted-foreground">{t("Reports to")} {isolate(p.manager)}</span> : null}
              {p.email ? <a className="text-sm underline" href={`mailto:${encodeURIComponent(p.email)}`}>{isolate(p.email)}</a> : null}
            </li>
          ))}
        </ul>
      )}
      {dir.data.truncated ? <p className="text-xs text-muted-foreground">{t("Narrow the search to see more people")}</p> : null}
    </PageStack>
  );
}
