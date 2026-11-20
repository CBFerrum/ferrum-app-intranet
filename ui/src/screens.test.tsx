// Whole screens drawn to markup from data already in the query cache, without a browser: they catch a screen that
// cannot draw what the server sends; how it feels is for a person with a browser.

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter, Route, Routes } from "react-router";
import { describe, expect, it } from "vitest";
import { keys } from "./api";
import { Card, Files, Thread } from "./Card";
import type { Row } from "./feed";
import { Home } from "./Home";
import { directoryKey, PeopleRoute } from "./People";
import { Pages, SpaceRoute } from "./Space";

const draw = (path: string, route: string, element: React.ReactElement, fill: (qc: QueryClient) => void = () => {}) => {
  const qc = new QueryClient();
  fill(qc);
  return renderToStaticMarkup(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[path]}>
        <Routes>
          <Route path={route} element={element} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  );
};

const me = { user: { id: "u", email: "ana@acme.test", full_name: "Ana", is_admin: false, roles: ["Intranet Member"] } };
const offered = ["👍", "❤️", "🎉"];
const news: Row = {
  id: "a1",
  title: "Office closed Friday",
  body: "Back **Monday**",
  status: "Published",
  published_at: "2026-11-03T09:00:00Z",
  language: "en",
  reactions: [
    { user_email: "ana@acme.test", symbol: "👍" },
    { user_email: "ben@acme.test", symbol: "👍" },
  ],
  translations: [{ language: "hi", title: "शुक्रवार बंद", body: "सोमवार को वापस" }],
};
const card = (a: Row, lang = "en") => draw("/", "/", <Card a={a} email="ana@acme.test" lang={lang} offered={offered} busy={false} onAcknowledge={() => {}} onChanged={() => {}} />);

describe("an announcement's card", () => {
  it("shows its reactions and links to its record", () => {
    const html = card(news);
    expect(html).toContain('href="/e/Announcement/a1"');
    expect(html).toContain("Office closed Friday");
    expect(html).toMatch(/aria-pressed="true"[^>]*>[^]*?👍[^]*?2/);
    expect(html).toContain('aria-expanded="false"');
  });

  it("says it is translated and offers the original", () => {
    const html = card(news, "hi");
    expect(html).toContain("शुक्रवार बंद");
    expect(html).toContain("Translated");
    expect(html).toContain("Show original");
    expect(html).toContain('lang="hi"');
    expect(html).toContain('dir="auto"');
  });

  it("draws a picture, a player and a download, and offers an svg", () => {
    const html = renderToStaticMarkup(
      <Files
        files={[
          { file: "/files/0192f3b6-0000-7000-8000-000000000001", content_type: "image/png", caption: "The lobby", file_name: "lobby.png" },
          { file: "/files/0192f3b6-0000-7000-8000-000000000002", content_type: "video/mp4", file_name: "tour.mp4" },
          { file: "/files/0192f3b6-0000-7000-8000-000000000003", content_type: "application/pdf", file_name: "rota.pdf" },
          { file: "/files/0192f3b6-0000-7000-8000-000000000004", content_type: "image/svg+xml", file_name: "logo.svg" },
          { file: "https://evil.test/x.png", content_type: "image/png", file_name: "evil.png" },
        ]}
      />,
    );
    expect(html).toContain('<img src="/files/0192f3b6-0000-7000-8000-000000000001" alt="The lobby"');
    expect(html).toContain("<video controls");
    expect(html).toContain("rota.pdf");
    expect(html).toContain("logo.svg");
    expect(html.match(/<img /g)).toHaveLength(1);
    expect(html).not.toContain("evil.test");
  });
});

describe("a thread", () => {
  it("lists comments and offers to write", () => {
    const html = draw("/", "/", <Thread id="a1" />, (qc) => {
      qc.setQueryData(keys.comments("a1"), { comments: [{ id: "c1", body: "Thanks!", author: "Ben", created_at: "2026-11-03T10:00:00Z", mine: true }] });
      qc.setQueryData(["people"], { users: [] });
    });
    expect(html).toContain("Thanks!");
    expect(html).toContain("Delete");
    expect(html).toContain("<textarea");
  });

  it("says when there are none", () => {
    const html = draw("/", "/", <Thread id="a1" />, (qc) => (qc.setQueryData(keys.comments("a1"), { comments: [] }), qc.setQueryData(["people"], { users: [] })));
    expect(html).toContain("No comments yet");
  });
});

const space: Row = { id: "s1", space_name: "Engineering", description: "Builders", visibility: "Members", owner: "lead@acme.test", pages_folder: "f1", active: true, members: [{ user_email: "ana@acme.test", member_role: "Member" }], links: [{ label: "Handbook", url: "https://handbook.acme.test" }] };
const post = { id: "p1", body: "Deploy at noon", author_name: "Lead", posted_at: "2026-11-03T09:00:00Z", removed: false, mine: false, can_remove: false };
const feedOf = (posts: unknown[]) => ({ pages: [{ posts, next: null }], pageParams: [undefined] });

describe("the home page", () => {
  it("shows posts from my spaces and offers to write, and links each space to its page", () => {
    const html = draw("/", "/", <Home />, (qc) => {
      qc.setQueryData(["me"], me);
      qc.setQueryData(["meta", "Announcement"], { actions: [{ name: "react", params: [{ name: "symbol", options: offered }] }] });
      qc.setQueryData(["intranet", "home"], { news: [{ id: "a1", title: "Office closed Friday" }], spaces: [space] });
      qc.setQueryData(["intranet", "announcement", "a1"], news);
      qc.setQueryData(keys.feed, feedOf([{ ...post, space: { id: "s1", name: "Engineering" } }]));
    });
    expect(html).toContain("From your spaces");
    expect(html).toContain("Deploy at noon");
    expect(html).toContain("Write in Engineering");
    expect(html).toContain('href="/space/s1"');
    expect(html).toContain("Leave");
  });

  it("says when nothing came from the spaces", () => {
    const html = draw("/", "/", <Home />, (qc) => {
      qc.setQueryData(["me"], me);
      qc.setQueryData(["intranet", "home"], { news: [], spaces: [] });
      qc.setQueryData(keys.feed, feedOf([]));
    });
    expect(html).toContain("Nothing from your spaces yet");
  });
});

const fill = (qc: QueryClient, apps: { app: string }[] = [{ app: "drive" }]) => {
  qc.setQueryData(["me"], me);
  qc.setQueryData(keys.space("s1"), space);
  qc.setQueryData(keys.posts("s1"), { pages: [{ posts: [post], next: null, member: true, can_post: true }], pageParams: [undefined] });
  qc.setQueryData(["intranet", "apps"], apps);
};

describe("a space's page", () => {
  it("shows posts, links, people and pages", () => {
    const html = draw("/space/s1", "/space/:id", <SpaceRoute />, (qc) => {
      fill(qc);
      qc.setQueryData(["intranet", "drive-space"], "ds1");
      qc.setQueryData(["intranet", "pages", "ds1", "f1"], {
        folder: { id: "f1" },
        breadcrumbs: [{ id: "f1", name: "Engineering" }],
        items: [
          { id: "d1", kind: "file", name: "Runbook", file_type: "doc", modified_at: "2026-11-02T09:00:00Z", modified_by: "Lead", permission: "view" },
          { id: "d2", kind: "folder", name: "Old", file_type: null, modified_at: null, modified_by: null, permission: "view" },
        ],
        total: 2,
      });
    });
    for (const text of ["Engineering", "Deploy at noon", "Handbook", "lead@acme.test", "ana@acme.test", "Runbook", 'href="/drive/item/d1"', "Filter pages", "Add or arrange pages in Drive"]) expect(html).toContain(text);
    expect(html.indexOf("Old")).toBeLessThan(html.indexOf("Runbook"));
  });

  it("tells someone without Drive where the pages are", () => {
    const html = draw("/space/s1", "/space/:id", <SpaceRoute />, (qc) => fill(qc, []));
    expect(html).toContain("keeps its pages in Drive, which you do not have");
    expect(html).not.toContain("Filter pages");
  });

  it("says whom to ask when Drive will not show the folder", () => {
    const html = draw("/", "/", <Pages folder="f1" canEdit={false} recordId="s1" />, (qc) => {
      qc.setQueryData(["intranet", "apps"], [{ app: "drive" }]);
      qc.setQueryData(["intranet", "drive-space"], "ds1");
      qc.getQueryCache().build(qc, { queryKey: ["intranet", "pages", "ds1", "f1"] }).setState({ status: "error", error: Object.assign(new Error("forbidden"), { status: 403 }), fetchStatus: "idle" });
    });
    expect(html).toContain("Ask its owner to share the folder");
  });

  it("offers an editor a folder to set, and shows others nothing", () => {
    const render = (canEdit: boolean) => draw("/", "/", <Pages folder={null} canEdit={canEdit} recordId="s1" />);
    expect(render(true)).toContain("Give this space a Drive folder for its pages");
    expect(render(false)).not.toContain("Drive folder");
  });
});

describe("the people page", () => {
  const dir = { available: true, truncated: false, people: [{ name: "Ana Rao", designation: "Engineer", department: "Sales", branch: "Pune", manager: "Lead", email: "ana@acme.test" }, { name: "Ben Okafor", designation: "Analyst", department: "Support", branch: "Delhi", manager: null, email: "ben@acme.test" }] };

  it("lists and filters", () => {
    const html = draw("/people", "/people", <PeopleRoute />, (qc) => qc.setQueryData(directoryKey("", "", ""), dir));
    for (const text of ["Ana Rao", "Engineer · Sales · Pune", "Reports to Lead", 'href="mailto:ana%40acme.test"', "Search by name", "<option>Support</option>", "<option>Delhi</option>"]) expect(html).toContain(text);
  });

  it("says when it is not available", () => {
    const html = draw("/people", "/people", <PeopleRoute />, (qc) => qc.setQueryData(directoryKey("", "", ""), { available: false, people: [], truncated: false }));
    expect(html).toContain("The directory needs People");
    expect(html).not.toContain("Search by name");
  });
});
