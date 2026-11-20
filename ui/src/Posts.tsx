// What members wrote in their spaces: the posts, the form to write one, and joining and leaving. The server decides
// who may read, write and remove; this draws what it answers.

import { useState } from "react";
import { Link } from "react-router";
import { formatMoment, isolate, t } from "@ferrum/client";
import { Button, confirmDialog, Markdown, toast } from "@ferrum/kit";
import { removePost, writePost, type Post } from "./api";
import type { Row } from "./feed";

const moment = (at: string) => formatMoment(at, { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });
const say = (e: unknown) => toast(e instanceof Error ? e.message : t("That did not work."), "error");

/** Whether `email` may write in a space, as the record shows it: its owner, an editor among its members, or a member
 *  where members may (an empty setting reads as ticked). */
export function mayWrite(space: Row, email: string): boolean {
  const me = email.toLowerCase();
  if (!me) return false;
  if (String(space.owner ?? "").toLowerCase() === me) return true;
  const row = (Array.isArray(space.members) ? (space.members as { user_email?: string; member_role?: string }[]) : []).find((m) => m.user_email?.toLowerCase() === me);
  return !!row && (row.member_role === "Editor" || space.members_post !== false);
}

/** Posts, newest first; a removed one says so without its text. `space` names the space of each post in the feed. */
export function PostList({ posts, spaceId, onChanged, showSpace }: { posts: Post[]; spaceId?: string; onChanged: () => void; showSpace?: boolean }) {
  const remove = async (p: Post) => {
    const space = spaceId ?? p.space?.id;
    if (!space) return;
    if (!(await confirmDialog({ title: t("Remove this post?"), confirmLabel: t("Remove"), danger: true }))) return;
    try {
      await removePost(space, p.id, t("Removed from the space's page"));
      onChanged();
    } catch (e) {
      say(e);
    }
  };
  return (
    <ul className="grid gap-3">
      {posts.map((p) => (
        <li key={p.id} className="card card-pad grid gap-1">
          <p className="text-xs text-muted-foreground">
            {showSpace && p.space ? (
              <>
                <Link to={`/space/${p.space.id}`} className="underline">{isolate(p.space.name ?? t("A space"))}</Link> ·{" "}
              </>
            ) : null}
            {isolate(p.author_name ?? "")} · {isolate(moment(p.posted_at))}
          </p>
          {p.removed && p.body === null ? <p className="text-sm italic text-muted-foreground">{t("This post was removed.")}</p> : <Markdown source={p.body ?? ""} />}
          {p.removed && p.body !== null ? <p className="text-xs italic text-muted-foreground">{t("Removed; only those who keep the space see it.")}</p> : null}
          {p.can_remove ? (
            <div>
              <Button size="sm" variant="ghost" onClick={() => void remove(p)}>
                {t("Remove")}
              </Button>
            </div>
          ) : null}
        </li>
      ))}
    </ul>
  );
}

/** A form to write in one of the spaces given (those the reader may write in). */
export function WriteBox({ spaces, onDone }: { spaces: { id: string; name: string }[]; onDone: () => void }) {
  const [space, setSpace] = useState(spaces[0]?.id ?? "");
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  if (spaces.length === 0) return null;
  const send = async () => {
    setBusy(true);
    try {
      await writePost(space, text);
      setText("");
      onDone();
    } catch (e) {
      // The server's words, as they are: why it was refused.
      say(e);
    } finally {
      setBusy(false);
    }
  };
  const named = spaces.length === 1 ? spaces[0]!.name : "";
  return (
    <form
      className="card card-pad grid gap-2"
      onSubmit={(e) => {
        e.preventDefault();
        void send();
      }}
    >
      {spaces.length > 1 ? (
        <label className="grid gap-1 text-sm">
          {t("Write in")}
          <select className="rounded-md border border-input bg-background p-2" value={space} onChange={(e) => setSpace(e.target.value)}>
            {spaces.map((s) => (
              <option key={s.id} value={s.id}>
                {s.name}
              </option>
            ))}
          </select>
        </label>
      ) : null}
      <label className="grid gap-1 text-sm">
        {named ? `${t("Write in")} ${named}` : t("Post")}
        <textarea className="min-h-20 rounded-md border border-input bg-background p-2" value={text} maxLength={10000} onChange={(e) => setText(e.target.value)} />
      </label>
      <div>
        <Button type="submit" size="sm" loading={busy} disabled={busy || !text.trim()}>
          {t("Post")}
        </Button>
      </div>
    </form>
  );
}
