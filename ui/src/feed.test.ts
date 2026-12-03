import { describe, expect, it } from "vitest";
import { acknowledgedAt, counts, feed, fileHref, fileKind, linkOk, mine, owes, shown, type Row } from "./feed";

describe("the intranet's home", () => {
  it("shows pinned news first, then the newest", () => {
    const rows: Row[] = [
      { id: "a", published_at: "2026-11-01T09:00:00Z" },
      { id: "b", published_at: "2026-11-03T09:00:00Z" },
      { id: "c", published_at: "2026-10-01T09:00:00Z", pinned: true },
    ];
    expect(feed(rows).map((r) => r.id)).toEqual(["c", "b", "a"]);
  });

  it("asks for an acknowledgement until the reader has given it", () => {
    const a: Row = { id: "a", status: "Published", needs_acknowledgement: true, acknowledgements: [{ user_email: "Ana@acme.test" }] };
    expect([owes(a, "ana@acme.test"), owes(a, "ben@acme.test"), owes({ ...a, needs_acknowledgement: false }, "ben@acme.test"), owes({ ...a, status: "Archived" }, "ben@acme.test")]).toEqual([
      false,
      true,
      false,
      false,
    ]);
  });

  it("says when the reader acknowledged", () => {
    const a: Row = { id: "a", acknowledgements: [{ user_email: "Ana@acme.test", acknowledged_at: "2026-11-06T06:50:00Z" }] };
    expect([acknowledgedAt(a, "ana@acme.test"), acknowledgedAt(a, "ben@acme.test"), acknowledgedAt(a, "")]).toEqual(["2026-11-06T06:50:00Z", undefined, undefined]);
  });

  it("shows links to the web or this workspace, never a script", () => {
    expect(["https://handbook.acme.test", "http://x.test/a", "/docs/f/policies"].every(linkOk)).toBe(true);
    expect(["javascript:alert(1)", "//evil.test", "data:text/html,hi", " https://x", "https://x y", ""].some(linkOk)).toBe(false);
  });
});

describe("reactions", () => {
  it("counts follow the offered order", () => {
    const rows = [{ symbol: "🎉" }, { symbol: "👍" }, { symbol: "🎉" }, { symbol: "🦄" }, {}];
    expect(counts(rows, ["👍", "❤️", "🎉"])).toEqual([
      ["👍", 1],
      ["🎉", 2],
      ["🦄", 1],
    ]);
  });

  it("finds my reaction whatever the case of my address", () => {
    const rows = [{ user_email: "Ana@Acme.test", symbol: "👍" }];
    expect([mine(rows, "ana@acme.test"), mine(rows, "ben@acme.test"), mine(rows, "")]).toEqual(["👍", undefined, undefined]);
  });
});

describe("languages", () => {
  const a: Row = {
    id: "a",
    title: "Closed Friday",
    body: "The office is closed.",
    language: "en",
    translations: [
      { language: "pt", title: "Fechado", body: "Fechado sexta." },
      { language: "pt-BR", title: "Fechado no Brasil", body: "Fechado." },
      { language: "hi", title: "बंद", body: "कार्यालय बंद है।" },
    ],
  };

  it("picks the reader's language exactly, then its family, then the original", () => {
    expect([shown(a, "pt-BR").title, shown(a, "pt-PT").title, shown(a, "hi").title, shown(a, "fr").title]).toEqual(["Fechado no Brasil", "Fechado", "बंद", "Closed Friday"]);
    expect(shown(a, "hi").translated).toBe(true);
    expect(shown(a, "fr").translated).toBe(false);
  });

  it("shows the original to a reader of its own language", () => {
    expect(shown(a, "en-GB")).toMatchObject({ title: "Closed Friday", translated: false });
    expect(shown({ ...a, language: "" }, "")).toMatchObject({ title: "Closed Friday", translated: false });
  });
});

describe("files", () => {
  it("draws pictures and videos, offers anything else, and never draws an svg", () => {
    expect([fileKind({ content_type: "image/png" }), fileKind({ content_type: "video/mp4" }), fileKind({ content_type: "application/pdf" }), fileKind({ content_type: "image/svg+xml" }), fileKind({})]).toEqual(["image", "video", "file", "file", "file"]);
  });

  it("uses only the address of a stored file", () => {
    expect([fileHref({ file: "/files/0192f3b6-0000-7000-8000-000000000001" }), fileHref({ file: "https://evil.test/x.png" }), fileHref({ file: "javascript:alert(1)" })]).toEqual(["/files/0192f3b6-0000-7000-8000-000000000001", undefined, undefined]);
  });
});
