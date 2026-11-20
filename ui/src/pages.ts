// What a space's page decides: its Drive pages in order, narrowed by a filter, and the way back up that never
// shows anything above the space's own folder.

export interface DriveItem {
  id: string;
  kind: "file" | "folder";
  name: string;
  file_type: string | null;
  modified_at: string | null;
  modified_by: string | null;
  permission: string;
}

export interface DriveListing {
  folder: DriveItem;
  breadcrumbs: { id: string; name: string }[];
  items: DriveItem[];
  total: number;
}

/** Folders first, then by name (ignoring case, numbers as numbers). */
export function sortPages(items: DriveItem[]): DriveItem[] {
  return [...items].sort((a, b) => Number(b.kind === "folder") - Number(a.kind === "folder") || a.name.localeCompare(b.name, undefined, { sensitivity: "base", numeric: true }));
}

/** The items whose name holds `text`, whatever the case. */
export function filterPages(items: DriveItem[], text: string): DriveItem[] {
  const q = text.trim().toLowerCase();
  return q ? items.filter((i) => i.name.toLowerCase().includes(q)) : items;
}

/** The breadcrumbs from the space's own folder down, never above it. */
export function crumbsFrom(crumbs: { id: string; name: string }[], root: string): { id: string; name: string }[] {
  const at = crumbs.findIndex((c) => c.id === root);
  return at < 0 ? crumbs.slice(-1) : crumbs.slice(at);
}
