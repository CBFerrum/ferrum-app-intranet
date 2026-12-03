// The intranet's home: the announcements meant for the reader, pinned first (reactions, comments, files, the
// reader's language, and a button for those that ask to be acknowledged); what members wrote in their spaces; and the
// spaces they may see. What is shown is what the server lets this person read.

import { useInfiniteQuery, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { api, docPath, currentLanguage, t, isolate } from "@ferrum/client";
import { Badge, Button, ButtonLink, HomeSection, HomeSkeleton, LoadFailed, PageHead, PageSplit, PageStack, Queue, QueueGrid, QueueItem, toast, useShellTitle } from "@ferrum/kit";
import { useEntityMeta, useMe } from "@ferrum/records";
import { getFeed, joinSpace, keys, leaveSpace } from "./api";
import { Card } from "./Card";
import { feed, linkOk, type Row } from "./feed";
import { mayWrite, PostList, WriteBox } from "./Posts";

const PAGE = 20;

const list = (entity: string, filters: unknown[], fields: string) =>
  api.get<{ rows: Row[] }>(docPath(entity), { filters: JSON.stringify(filters), fields, limit: 200, titles: true }).then((r) => r.rows);

/** One announcement, whole: its tables (reactions, files, translations, acknowledgements) come with the record. */
function Whole({ summary, email, offered, onChanged }: { summary: Row; email: string; offered: string[]; onChanged: () => void }) {
  const qc = useQueryClient();
  const [busy, setBusy] = useState(false);
  const key = ["intranet", "announcement", summary.id];
  const q = useQuery({ queryKey: key, queryFn: ({ signal }) => api.get<Row>(docPath("Announcement", summary.id), { titles: true }, signal).then((d) => ({ ...summary, ...d })) });
  const again = () => qc.invalidateQueries({ queryKey: key });
  const acknowledge = async (a: Row) => {
    setBusy(true);
    try {
      await api.post(docPath("Announcement", a.id, "actions", "acknowledge"), {});
      toast(t("Acknowledged."));
      await again();
    } catch (e) {
      toast(e instanceof Error ? e.message : t("That did not work."), "error");
      onChanged();
    } finally {
      setBusy(false);
    }
  };
  if (q.isPending) return <p className="card card-pad text-sm text-muted-foreground" role="status">{isolate(String(summary.title ?? ""))}</p>;
  if (q.isError) return <LoadFailed error={q.error} onRetry={() => void q.refetch()} />;
  return <Card a={q.data} email={email} lang={currentLanguage()} offered={offered} busy={busy} onAcknowledge={(a) => void acknowledge(a)} onChanged={() => void again()} />;
}

export function Home() {
  useShellTitle(t("Intranet"));
  const qc = useQueryClient();
  const email = useMe().data?.user.email ?? "";
  const meta = useEntityMeta("Announcement").data;
  // The symbols come from the server's description of the react action, never from a list in this page.
  const offered = meta?.actions.find((a) => a.name === "react")?.params?.find((p) => p.name === "symbol")?.options ?? [];
  const [shownCount, setShownCount] = useState(PAGE);
  const q = useQuery({
    queryKey: ["intranet", "home"],
    queryFn: async () => {
      const [news, spaces] = await Promise.all([
        list("Announcement", [["status", "=", "Published"]], "title,pinned,published_at,status"),
        list("IntranetSpace", [], "space_name,description,visibility,pages_folder,active,owner,members_post"),
      ]);
      // The spaces' tables (members, links) come with the record.
      const open = await Promise.all(spaces.filter((s) => s.active !== false).map((s) => api.get<Row>(docPath("IntranetSpace", s.id)).then((d) => ({ ...s, ...d }))));
      return { news: feed(news), spaces: open };
    },
    refetchInterval: 60_000,
  });
  const posts = useInfiniteQuery({
    queryKey: keys.feed,
    queryFn: ({ pageParam }) => getFeed(pageParam),
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.next ?? undefined,
  });
  // A link to the directory only where People is connected: the first question says.
  const directory = useQuery({ queryKey: ["intranet", "people", "", "", ""], queryFn: () => api.get<{ available: boolean }>("/api/app/intranet/people", { limit: 1 }) });
  const head = (
    <PageHead
      title={t("Intranet")}
      actions={
        <span className="flex gap-1">
          {directory.data?.available ? <ButtonLink to="/people">{t("People")}</ButtonLink> : null}
          <ButtonLink to="/e/Announcement">{t("All announcements")}</ButtonLink>
        </span>
      }
    />
  );
  if (q.isPending) return <PageStack>{head}<HomeSkeleton queues={2} /></PageStack>;
  if (q.isError) return <PageStack>{head}<LoadFailed error={q.error} onRetry={() => void q.refetch()} /></PageStack>;

  const refresh = () => {
    void qc.invalidateQueries({ queryKey: ["intranet"] });
  };
  const change = async (what: Promise<unknown>) => {
    try {
      await what;
      refresh();
    } catch (e) {
      toast(e instanceof Error ? e.message : t("That did not work."), "error");
    }
  };
  const mine = (s: Row) => String(s.owner ?? "").toLowerCase() === email.toLowerCase() || (Array.isArray(s.members) ? (s.members as { user_email?: string }[]) : []).some((m) => m.user_email?.toLowerCase() === email.toLowerCase());
  const writable = q.data.spaces.filter((s) => mayWrite(s, email)).map((s) => ({ id: s.id, name: String(s.space_name) }));
  const allPosts = posts.data?.pages.flatMap((p) => p.posts) ?? [];

  return (
    <PageStack>
      {head}
      <PageSplit
        main={
          <>
            <HomeSection title={t("News")} empty={t("Nothing new.")}>
              <div className="flex flex-col gap-3">
                {q.data.news.slice(0, shownCount).map((a) => (
                  <Whole key={a.id} summary={a} email={email} offered={offered} onChanged={refresh} />
                ))}
                {q.data.news.length > shownCount ? (
                  <div>
                    <Button variant="default" onClick={() => setShownCount(shownCount + PAGE)}>
                      {t("Show more")}
                    </Button>
                  </div>
                ) : null}
              </div>
            </HomeSection>
            <HomeSection title={t("From your spaces")} empty={t("Nothing from your spaces yet")}>
              <div className="flex flex-col gap-3">
                <WriteBox spaces={writable} onDone={refresh} />
                {posts.isError ? <LoadFailed error={posts.error} onRetry={() => void posts.refetch()} /> : null}
                {allPosts.length === 0 && posts.isSuccess ? <p className="text-sm text-muted-foreground">{t("Nothing from your spaces yet")}</p> : null}
                {allPosts.length > 0 ? <PostList posts={allPosts} showSpace onChanged={refresh} /> : null}
                {posts.hasNextPage ? (
                  <div>
                    <Button variant="default" onClick={() => void posts.fetchNextPage()}>
                      {t("Show more")}
                    </Button>
                  </div>
                ) : null}
              </div>
            </HomeSection>
          </>
        }
        aside={
          <QueueGrid columns={1}>
            <Queue title={t("Spaces")} count={q.data.spaces.length} empty={t("No spaces yet.")}>
              {q.data.spaces.map((s) => {
                const links = (Array.isArray(s.links) ? (s.links as { label?: string; url?: string }[]) : []).filter((l) => linkOk(l.url ?? ""));
                const pages = typeof s.pages_folder === "string" && s.pages_folder;
                const owner = String(s.owner ?? "").toLowerCase() === email.toLowerCase();
                return (
                  <QueueItem
                    key={s.id}
                    to={`/space/${s.id}`}
                    title={isolate(String(s.space_name))}
                    meta={s.description ? String(s.description) : undefined}
                    trailing={s.visibility === "Members" ? <Badge tone="neutral">{t("Members")}</Badge> : undefined}
                    action={
                      <span className="flex flex-wrap justify-end gap-1">
                        {!mine(s) && s.visibility === "Everyone" ? <Button size="sm" onClick={() => void change(joinSpace(s.id))}>{t("Join")}</Button> : null}
                        {mine(s) && !owner ? <Button size="sm" variant="default" onClick={() => void change(leaveSpace(s.id))}>{t("Leave")}</Button> : null}
                        {pages ? <ButtonLink href={`/drive/${encodeURIComponent(String(s.pages_folder))}`}>{t("Pages")}</ButtonLink> : null}
                        {links.map((l) => (
                          <ButtonLink key={l.url} href={l.url ?? ""} target={l.url?.startsWith("/") ? undefined : "_blank"}>
                            {isolate(l.label ?? "")}
                          </ButtonLink>
                        ))}
                      </span>
                    }
                  />
                );
              })}
            </Queue>
          </QueueGrid>
        }
      />
    </PageStack>
  );
}
