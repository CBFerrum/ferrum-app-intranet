import { describe, expect, it } from "vitest";
import { crumbsFrom, filterPages, sortPages, type DriveItem } from "./space";

const item = (name: string, kind: "file" | "folder" = "file"): DriveItem => ({ id: name, kind, name, file_type: null, modified_at: null, modified_by: null, permission: "view" });

describe("a space's pages", () => {
  it("sorts folders first, then by name", () => {
    const names = sortPages([item("b.doc"), item("Archive", "folder"), item("a.doc"), item("Z", "folder"), item("a10.doc"), item("a9.doc")]).map((i) => i.name);
    expect(names).toEqual(["Archive", "Z", "a.doc", "a9.doc", "a10.doc", "b.doc"]);
  });

  it("filters by name whatever the case", () => {
    expect(filterPages([item("Handbook"), item("Rota"), item("handbook 2")], " HAND").map((i) => i.name)).toEqual(["Handbook", "handbook 2"]);
    expect(filterPages([item("a")], "")).toHaveLength(1);
  });

  it("never shows the way above the space's folder", () => {
    const crumbs = [{ id: "root", name: "My files" }, { id: "team", name: "Team" }, { id: "sub", name: "Sub" }];
    expect(crumbsFrom(crumbs, "team").map((c) => c.id)).toEqual(["team", "sub"]);
    expect(crumbsFrom(crumbs, "gone").map((c) => c.id)).toEqual(["sub"]);
  });
});
