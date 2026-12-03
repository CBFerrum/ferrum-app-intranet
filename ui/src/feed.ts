// What the home page decides: the order announcements are read in, whether one still waits for the
// reader's acknowledgement, and which links may be shown (the same rule the server keeps).

export interface Row {
  id: string;
  [k: string]: unknown;
}

/** Pinned first, then the newest. */
export function feed(list: Row[]): Row[] {
  return [...list].sort((a, b) => Number(!!b.pinned) - Number(!!a.pinned) || String(b.published_at ?? "").localeCompare(String(a.published_at ?? "")));
}

/** Whether `email` is still to acknowledge an announcement that asks. */
export function owes(a: Row, email: string): boolean {
  if (!a.needs_acknowledgement || a.status !== "Published" || !email) return false;
  const acks = Array.isArray(a.acknowledgements) ? (a.acknowledgements as { user_email?: string }[]) : [];
  return !acks.some((r) => r.user_email?.toLowerCase() === email.toLowerCase());
}

/** When `email` acknowledged an announcement, if they did. */
export function acknowledgedAt(a: Row, email: string): string | undefined {
  const acks = Array.isArray(a.acknowledgements) ? (a.acknowledgements as { user_email?: string; acknowledged_at?: string }[]) : [];
  return email ? acks.find((r) => r.user_email?.toLowerCase() === email.toLowerCase())?.acknowledged_at : undefined;
}

/** A web address or a page of this workspace, never a script or another site by `//`. */
export function linkOk(url: string): boolean {
  return !!url && !/[\s\p{Cc}]/u.test(url) && (url.startsWith("https://") || url.startsWith("http://") || (url.startsWith("/") && !url.startsWith("//")));
}

// ── Reactions ──

export interface ReactionRow {
  user_email?: string;
  symbol?: string;
}

const reactionRows = (a: Row): ReactionRow[] => (Array.isArray(a.reactions) ? (a.reactions as ReactionRow[]) : []);

/** How many people chose each symbol, in the order the symbols are offered (those not offered after them); none with 0. */
export function counts(rows: ReactionRow[], offered: string[]): [string, number][] {
  const n = new Map<string, number>();
  for (const r of rows) if (r.symbol) n.set(r.symbol, (n.get(r.symbol) ?? 0) + 1);
  const known = offered.filter((s) => n.has(s));
  return [...known, ...[...n.keys()].filter((s) => !offered.includes(s))].map((s) => [s, n.get(s)!]);
}

/** The symbol `email` chose, whatever the case of their address. */
export function mine(rows: ReactionRow[], email: string): string | undefined {
  return email ? rows.find((r) => r.user_email?.toLowerCase() === email.toLowerCase())?.symbol : undefined;
}

export const reactionsOf = (a: Row) => reactionRows(a);

// ── Languages ──

export interface Shown {
  title: string;
  body: string;
  language: string;
  translated: boolean;
}

const first = (tag: string) => tag.split("-")[0]!.toLowerCase();

/** What to draw of an announcement for a reader of `lang`: the translation of exactly their language, else of their
 *  language's family (`pt` for `pt-BR`), else the original. A reader of the original's language reads the original. */
export function shown(a: Row, lang: string): Shown {
  const own = typeof a.language === "string" ? a.language : "";
  const original: Shown = { title: String(a.title ?? ""), body: String(a.body ?? ""), language: own, translated: false };
  if (!lang || (own && first(own) === first(lang))) return original;
  const rows = (Array.isArray(a.translations) ? a.translations : []) as { language?: string; title?: string; body?: string }[];
  const hit = rows.find((x) => x.language?.toLowerCase() === lang.toLowerCase()) ?? rows.find((x) => x.language && first(x.language) === first(lang));
  return hit ? { title: String(hit.title ?? ""), body: String(hit.body ?? ""), language: hit.language ?? "", translated: true } : original;
}

// ── Files ──

export interface FileRow {
  file?: string;
  caption?: string;
  file_name?: string;
  content_type?: string;
}

/** How a file on an announcement is shown: a picture (never an SVG, which is offered), a video, or a download. */
export function fileKind(f: FileRow): "image" | "video" | "file" {
  const type = (f.content_type ?? "").toLowerCase();
  if (type.startsWith("image/") && type !== "image/svg+xml") return "image";
  return type.startsWith("video/") ? "video" : "file";
}

/** A file's address only when it is one of this workspace's stored files, never text from elsewhere. */
export const fileHref = (f: FileRow): string | undefined => (f.file && /^\/files\/[0-9a-f-]{36}$/i.test(f.file) ? f.file : undefined);
