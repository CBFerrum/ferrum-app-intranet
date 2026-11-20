// A space's page: what its members wrote, its links and people, and its pages, which are Drive files written in
// Docs and listed here with Drive's own answer (so a folder Drive will not show this reader says whom to ask).

import { useInfiniteQuery, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useParams } from "react-router";
import { api, docPath, formatMoment, isolate, shell, t } from "@ferrum/client";
import { Badge, Button, ButtonLink, LoadFailed, PageHead, PageSplit, PageStack, Queue, QueueGrid, StatePanel, toast, useShellTitle } from "@ferrum/kit";
import { useMe } from "@ferrum/records";
import { getPosts, joinSpace, keys, leaveSpace } from "./api";
import { linkOk, type Row } from "./feed";
import { mayWrite, PostList, WriteBox } from "./Posts";
import { crumbsFrom, filterPages, sortPages, type DriveListing } from "./pages";

const MOST_PEOPLE = 50;
const when = (at: string | null) => (at ? formatMoment(at, { day: "numeric", month: "short" }) : "");
const refused = (e: unknown) => [401, 403, 404].includes((e as { status?: number } | null)?.status ?? 0);

/** The pages of a space: its Drive folder, listed and opened in place; a file opens in Drive's own editor. */
export function Pages({ folder, canEdit, recordId }: { folder: string | null; canEdit: boolean; recordId: string }) {
  const [open, setOpen] = useState<string | null>(null);
  const [filter, setFilter] = useState("");
  const apps = useQuery({ queryKey: ["intranet", "apps"], queryFn: () => shell().apps() });
  const hasDrive = apps.data?.some((a) => a.app === "drive") ?? false;
  const mine = useQuery({
    queryKey: ["intranet", "drive-space"],
    enabled: !!folder && hasDrive,
    queryFn: ({ signal }) => api.get<{ rows: { id: string }[] }>(docPath("DriveSpace"), { fields: "owner", limit: 1 }, signal).then((r) => r.rows[0]?.id ?? null),
  });
  const at = open ?? folder ?? "";
  const listing = useQuery({
    queryKey: ["intranet", "pages", mine.data, at],
    enabled: !!mine.data && !!folder,
    retry: false,
    // A folder Drive refused is not asked again by opening the page again: it says whom to ask.
    retryOnMount: false,
    queryFn: () => api.post<DriveListing>(docPath("DriveSpace", mine.data!, "actions", "list_folder"), { folder: at, limit: 200 }),
  });
  if (!folder) {
    return canEdit ? (
      <p className="text-sm">
        {t("Give this space a Drive folder for its pages")}{" "}
        <ButtonLink to={`/e/IntranetSpace/${recordId}`}>{t("Open the space")}</ButtonLink>
      </p>
    ) : null;
  }
  if (apps.isPending) return <p className="text-sm text-muted-foreground" role="status">{t("Loading pages…")}</p>;
  if (!hasDrive) return <p className="text-sm text-muted-foreground">{t("This space keeps its pages in Drive, which you do not have")}</p>;
  if (mine.isSuccess && mine.data === null) {
    return (
      <p className="text-sm">
        {t("Open Drive once to set up your files")} <ButtonLink href="/drive">{t("Open Drive")}</ButtonLink>
      </p>
    );
  }
  if (listing.isError) {
    return refused(listing.error) ? (
      <p className="text-sm text-muted-foreground">{t("You cannot see this space's pages. Ask its owner to share the folder with the space's members in Drive.")}</p>
    ) : (
      <LoadFailed error={listing.error} onRetry={() => void listing.refetch()} />
    );
  }
  if (!listing.data) return <p className="text-sm text-muted-foreground" role="status">{t("Loading pages…")}</p>;
  const crumbs = crumbsFrom(listing.data.breadcrumbs, folder);
  const items = filterPages(sortPages(listing.data.items), filter);
  return (
    <div className="grid gap-2">
      {crumbs.length > 1 ? (
        <nav aria-label={t("Folders")} className="flex flex-wrap gap-1 text-sm">
          {crumbs.map((c, i) => (
            <span key={c.id}>
              {i > 0 ? " / " : ""}
              {i < crumbs.length - 1 ? (
                <Button size="sm" variant="ghost" onClick={() => setOpen(c.id === folder ? null : c.id)}>{isolate(c.name)}</Button>
              ) : (
                isolate(c.name)
              )}
            </span>
          ))}
        </nav>
      ) : null}
      <label className="grid gap-1 text-sm">
        {t("Filter pages")}
        <input className="rounded-md border border-input bg-background p-2" value={filter} onChange={(e) => setFilter(e.target.value)} />
      </label>
      {items.length === 0 ? (
        <p className="text-sm text-muted-foreground">{listing.data.items.length === 0 ? t("No pages yet") : t("No page matches")}</p>
      ) : (
        <ul className="grid gap-1">
          {items.map((i) => (
            <li key={i.id} className="flex flex-wrap items-baseline justify-between gap-2 text-sm">
              {i.kind === "folder" ? (
                <Button size="sm" variant="ghost" onClick={() => setOpen(i.id)}>{isolate(i.name)}</Button>
              ) : (
                <a className="underline" href={`/drive/item/${encodeURIComponent(i.id)}`}>{isolate(i.name)}</a>
              )}
              <span className="text-xs text-muted-foreground">{isolate([i.modified_by, when(i.modified_at)].filter(Boolean).join(" · "))}</span>
            </li>
          ))}
        </ul>
      )}
      <div>
        <ButtonLink href={`/drive/${encodeURIComponent(folder)}`}>{t("Add or arrange pages in Drive")}</ButtonLink>
      </div>
    </div>
  );
}

export function SpaceRoute() {
  const { id = "" } = useParams();
  const qc = useQueryClient();
  const me = useMe().data;
  const email = me?.user.email ?? "";
  const space = useQuery({ queryKey: keys.space(id), queryFn: ({ signal }) => api.get<Row>(docPath("IntranetSpace", id), undefined, signal) });
  const posts = useInfiniteQuery({
    queryKey: keys.posts(id),
    queryFn: ({ pageParam }) => getPosts(id, pageParam),
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.next ?? undefined,
  });
  useShellTitle(String(space.data?.space_name ?? t("Space")));
  const head = <PageHead title={String(space.data?.space_name ?? t("Space"))} />;
  if (space.isPending) return <PageStack>{head}<p role="status" className="text-sm text-muted-foreground">{t("Loading…")}</p></PageStack>;
  if (space.isError) {
    return <PageStack>{head}{refused(space.error) ? <StatePanel kind="empty" title={t("Space not found")} /> : <LoadFailed error={space.error} onRetry={() => void space.refetch()} />}</PageStack>;
  }
  const s = space.data;
  const refresh = () => void qc.invalidateQueries({ queryKey: ["intranet"] });
  const change = async (what: Promise<unknown>) => {
    try {
      await what;
      refresh();
    } catch (e) {
      toast(e instanceof Error ? e.message : t("That did not work."), "error");
    }
  };
  const members = (Array.isArray(s.members) ? (s.members as { user_email?: string }[]) : []).map((m) => String(m.user_email ?? ""));
  const people = [String(s.owner ?? ""), ...members].filter(Boolean);
  const isMember = people.some((p) => p.toLowerCase() === email.toLowerCase());
  const owner = String(s.owner ?? "").toLowerCase() === email.toLowerCase();
  const editor = !!me?.user.is_admin || !!me?.user.roles.includes("Intranet Editor") || owner;
  const links = (Array.isArray(s.links) ? (s.links as { label?: string; url?: string }[]) : []).filter((l) => linkOk(l.url ?? ""));
  const pages = typeof s.pages_folder === "string" && s.pages_folder ? s.pages_folder : null;
  const first = posts.data?.pages[0];
  const all = posts.data?.pages.flatMap((p) => p.posts) ?? [];
  return (
    <PageStack>
      <PageHead
        title={String(s.space_name)}
        actions={
          <span className="flex flex-wrap gap-1">
            {s.visibility === "Members" ? <Badge tone="neutral">{t("Members")}</Badge> : null}
            <Badge tone="neutral">{`${people.length} ${t("people")}`}</Badge>
            {!isMember && s.visibility === "Everyone" ? <Button size="sm" onClick={() => void change(joinSpace(id))}>{t("Join")}</Button> : null}
            {isMember && !owner ? <Button size="sm" variant="default" onClick={() => void change(leaveSpace(id))}>{t("Leave")}</Button> : null}
            {editor ? <ButtonLink to={`/e/IntranetSpace/${id}`}>{t("Open the space")}</ButtonLink> : null}
          </span>
        }
      />
      {s.description ? <p className="text-sm">{isolate(String(s.description))}</p> : null}
      <PageSplit
        main={
          <div className="grid gap-3">
            {first?.can_post || mayWrite(s, email) ? <WriteBox spaces={[{ id, name: String(s.space_name) }]} onDone={refresh} /> : null}
            {posts.isPending ? <p className="text-sm text-muted-foreground" role="status">{t("Loading…")}</p> : null}
            {posts.isError ? <LoadFailed error={posts.error} onRetry={() => void posts.refetch()} /> : null}
            {posts.isSuccess && all.length === 0 ? <p className="text-sm text-muted-foreground">{t("Nothing from your spaces yet")}</p> : null}
            {all.length > 0 ? <PostList posts={all} spaceId={id} onChanged={refresh} /> : null}
            {posts.hasNextPage ? <div><Button variant="default" onClick={() => void posts.fetchNextPage()}>{t("Show more")}</Button></div> : null}
          </div>
        }
        aside={
          <QueueGrid columns={1}>
            {pages || editor ? (
              <section aria-label={t("Pages")} className="card card-pad grid gap-2">
                <h3 className="text-sm font-semibold">{t("Pages")}</h3>
                <Pages folder={pages} canEdit={editor} recordId={id} />
              </section>
            ) : null}
            {links.length > 0 ? (
              <Queue title={t("Links")} count={links.length} empty="">
                <ul className="grid gap-1 p-2 text-sm">
                  {links.map((l) => (
                    <li key={l.url}>
                      <a className="underline" href={l.url} target={l.url?.startsWith("/") ? undefined : "_blank"} rel="noreferrer noopener">{isolate(l.label ?? l.url ?? "")}</a>
                    </li>
                  ))}
                </ul>
              </Queue>
            ) : null}
            <Queue title={t("People")} count={people.length} empty={t("No one yet")}>
              <ul className="grid gap-1 p-2 text-sm">
                {people.slice(0, MOST_PEOPLE).map((p) => (
                  <li key={p}>{isolate(p)}</li>
                ))}
                {people.length > MOST_PEOPLE ? <li className="text-muted-foreground">{`${t("and")} ${people.length - MOST_PEOPLE} ${t("more")}`}</li> : null}
              </ul>
            </Queue>
          </QueueGrid>
        }
      />
    </PageStack>
  );
}
