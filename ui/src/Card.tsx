// One announcement as the home page draws it: its title (a link to the record), its text in the reader's language
// with the original a press away, its files, who reacted, and its comments. What is shown is the record the server
// let this reader read; every change is the same operation the gate offers (acknowledge, react, comment).

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import { api, docPath, formatMoment, isolate, t } from "@ferrum/client";
import { Badge, Button, confirmDialog, LoadFailed, Markdown, toast } from "@ferrum/kit";
import { Composer, usePeople } from "@ferrum/records";
import { keys } from "./api";
import { acknowledgedAt, counts, fileHref, fileKind, mine, owes, reactionsOf, shown, type FileRow, type Row } from "./feed";

const day = (at: unknown) => (typeof at === "string" ? formatMoment(at, { day: "numeric", month: "short", year: "numeric" }) : "");
const moment = (at: unknown) => (typeof at === "string" ? formatMoment(at, { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" }) : "");
const say = (e: unknown) => toast(e instanceof Error ? e.message : t("That did not work."), "error");

export interface Comment {
  id: string;
  body: string;
  author?: string | null;
  author_email?: string | null;
  created_at: string;
  mine: boolean;
}

/** The files of an announcement: pictures drawn, videos played, anything else offered; one that fails to load is
 *  offered as a link. A file is drawn only from the address of a stored file, never from text. */
export function Files({ files }: { files: FileRow[] }) {
  const [failed, setFailed] = useState<Set<string>>(new Set());
  const rows = files.filter((f) => fileHref(f));
  if (rows.length === 0) return null;
  const link = (f: FileRow) => (
    <a className="underline" href={fileHref(f)} target="_blank" rel="noreferrer noopener" download={fileKind(f) === "file" ? f.file_name || true : undefined}>
      {isolate(f.file_name || t("File"))}
    </a>
  );
  return (
    <ul className="grid gap-3 sm:grid-cols-2" aria-label={t("Files")}>
      {rows.map((f, i) => {
        const kind = failed.has(f.file!) ? "file" : fileKind(f);
        const alt = f.caption || f.file_name || "";
        return (
          <li key={`${f.file}-${i}`} className="grid gap-1">
            {kind === "image" ? (
              <a href={fileHref(f)} target="_blank" rel="noreferrer noopener">
                <img src={fileHref(f)} alt={alt} loading="lazy" className="max-h-80 w-full rounded-md object-cover" onError={() => setFailed(new Set(failed).add(f.file!))} />
              </a>
            ) : kind === "video" ? (
              <video controls preload="metadata" src={fileHref(f)} aria-label={alt} className="w-full rounded-md" onError={() => setFailed(new Set(failed).add(f.file!))} />
            ) : (
              <p className="text-sm">{link(f)}</p>
            )}
            {f.caption ? <p className="text-xs text-muted-foreground">{isolate(f.caption)}</p> : null}
            {kind === "video" ? <p className="text-xs">{link(f)}</p> : null}
          </li>
        );
      })}
    </ul>
  );
}

/** The symbols people chose, each with its count and the reader's own marked, and a choice of the offered ones. */
export function Reactions({ a, email, offered, onChanged }: { a: Row; email: string; offered: string[]; onChanged: () => void }) {
  const [choosing, setChoosing] = useState(false);
  const rows = reactionsOf(a);
  const own = mine(rows, email);
  const send = useMutation({
    mutationFn: (symbol: string) => api.post(docPath("Announcement", a.id, "actions", "react"), { symbol }),
    onSuccess: () => {
      setChoosing(false);
      onChanged();
    },
    onError: say,
  });
  return (
    <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label={t("Reactions")}>
      {counts(rows, offered).map(([symbol, n]) => (
        <Button key={symbol} size="sm" variant={symbol === own ? "default" : "outline"} aria-pressed={symbol === own} disabled={send.isPending} onClick={() => send.mutate(symbol === own ? "" : symbol)}>
          <span aria-hidden="true">{symbol}</span> {n}
          <span className="sr-only">{t("React with")} {symbol}, {n}</span>
        </Button>
      ))}
      {offered.length > 0 ? (
        <Button size="sm" variant="ghost" aria-expanded={choosing} onClick={() => setChoosing(!choosing)}>
          {t("React")}
        </Button>
      ) : null}
      {choosing
        ? offered.map((symbol) => (
            <Button key={symbol} size="sm" variant="ghost" aria-label={`${t("React with")} ${symbol}`} disabled={send.isPending} onClick={() => send.mutate(symbol === own ? "" : symbol)}>
              {symbol}
            </Button>
          ))
        : null}
    </div>
  );
}

/** An announcement's comments: the platform's own, listed, written and (for the author) deleted. */
export function Thread({ id }: { id: string }) {
  const qc = useQueryClient();
  const people = usePeople().data?.users ?? [];
  const q = useQuery({ queryKey: keys.comments(id), queryFn: ({ signal }) => api.get<{ comments: Comment[] }>(docPath("Announcement", id, "comments"), undefined, signal) });
  const again = () => qc.invalidateQueries({ queryKey: keys.comments(id) });
  const post = async (body: string, mentions: string[]) => {
    try {
      await api.post(docPath("Announcement", id, "comments"), { body, mentions });
      await again();
      return true;
    } catch (e) {
      say(e);
      return false;
    }
  };
  const remove = async (c: Comment) => {
    if (!(await confirmDialog({ title: t("Delete this comment?"), confirmLabel: t("Delete"), danger: true }))) return;
    try {
      await api.del(`/api/comments/${c.id}`);
      await again();
    } catch (e) {
      say(e);
    }
  };
  return (
    <section aria-label={t("Comments")} className="grid gap-2 border-t pt-2">
      {q.isPending ? (
        <p className="text-sm text-muted-foreground" role="status">{t("Loading comments…")}</p>
      ) : q.isError ? (
        <LoadFailed error={q.error} onRetry={() => void q.refetch()} />
      ) : q.data.comments.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("No comments yet")}</p>
      ) : (
        <ul className="grid gap-2">
          {q.data.comments.map((c) => (
            <li key={c.id} className="grid gap-0.5">
              <p className="text-xs text-muted-foreground">
                {isolate(c.author ?? c.author_email ?? "")} · {isolate(moment(c.created_at))}
              </p>
              <Markdown source={c.body} />
              {c.mine ? (
                <div>
                  <Button size="sm" variant="ghost" onClick={() => void remove(c)}>
                    {t("Delete")}
                  </Button>
                </div>
              ) : null}
            </li>
          ))}
        </ul>
      )}
      <Composer people={people} onPost={post} />
    </section>
  );
}

export function Card({ a, email, lang, offered, busy, onAcknowledge, onChanged }: { a: Row; email: string; lang: string; offered: string[]; busy: boolean; onAcknowledge: (a: Row) => void; onChanged: () => void }) {
  const [original, setOriginal] = useState(false);
  const [comments, setComments] = useState(false);
  const view = original ? shown({ ...a, translations: [] }, "") : shown(a, lang);
  const space = (a._titles as Record<string, string> | undefined)?.space;
  const files = (Array.isArray(a.files) ? a.files : []) as FileRow[];
  return (
    <article className="card card-pad grid gap-2" aria-label={view.title}>
      <header className="flex flex-wrap items-start justify-between gap-x-3 gap-y-1">
        <h3 className="text-base font-semibold">
          <Link to={`/e/Announcement/${a.id}`} className="hover:underline">
            {isolate(view.title)}
          </Link>
        </h3>
        <span className="flex flex-wrap items-center gap-1.5">
          {a.pinned ? <Badge tone="blue">{t("Pinned")}</Badge> : null}
          {a.space ? <Badge tone="neutral">{space ?? t("A space")}</Badge> : null}
        </span>
      </header>
      <p className="text-xs text-muted-foreground">{isolate(day(a.published_at))}</p>
      {view.translated || original ? (
        <p className="text-xs text-muted-foreground">
          {original ? null : <>{t("Translated")} </>}
          <Button size="sm" variant="ghost" onClick={() => setOriginal(!original)}>
            {original ? t("Show translation") : t("Show original")}
          </Button>
        </p>
      ) : null}
      <div lang={view.language || undefined} dir="auto">
        <Markdown source={view.body} />
      </div>
      <Files files={files} />
      {owes(a, email) ? (
        <div>
          <Button size="sm" disabled={busy} onClick={() => onAcknowledge(a)}>
            {t("Acknowledge")}
          </Button>
        </div>
      ) : acknowledgedAt(a, email) ? (
        <p className="text-xs text-muted-foreground">
          {t("You acknowledged it on")} {isolate(day(acknowledgedAt(a, email)))}.
        </p>
      ) : null}
      <Reactions a={a} email={email} offered={offered} onChanged={onChanged} />
      <div>
        <Button size="sm" variant="ghost" aria-expanded={comments} onClick={() => setComments(!comments)}>
          {t("Comments")}
        </Button>
      </div>
      {comments ? <Thread id={a.id} /> : null}
    </article>
  );
}
