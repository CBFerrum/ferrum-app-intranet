// The intranet's calls: its read routes, and the space actions through the generic action route.

import { api, docPath } from "@ferrum/client";

const seg = encodeURIComponent;

export interface Post {
  id: string;
  space?: { id: string; name: string | null };
  body: string | null;
  author_name: string | null;
  posted_at: string;
  removed: boolean;
  mine: boolean;
  can_remove: boolean;
}

export interface PostPage {
  posts: Post[];
  next: string | null;
  member?: boolean;
  can_post?: boolean;
}

export const keys = {
  feed: ["intranet", "feed"] as const,
  posts: (space: string) => ["intranet", "posts", space] as const,
  space: (space: string) => ["intranet", "space", space] as const,
  comments: (id: string) => ["intranet", "comments", id] as const,
  meta: ["intranet", "meta"] as const,
};

export const getFeed = (before?: string) => api.get<PostPage>("/api/app/intranet/feed", { before, limit: 10 });
export const getPosts = (space: string, before?: string) => api.get<PostPage>(`/api/app/intranet/spaces/${seg(space)}/posts`, { before, limit: 20 });

const act = <T>(entity: string, id: string, name: string, body: unknown = {}) => api.post<T>(docPath(entity, id, "actions", name), body);
export const joinSpace = (space: string) => act("IntranetSpace", space, "join");
export const leaveSpace = (space: string) => act("IntranetSpace", space, "leave");
export const writePost = (space: string, body: string) => act("IntranetSpace", space, "post", { body });
export const removePost = (space: string, post: string, reason: string) => act("IntranetSpace", space, "remove_post", { post, reason });
export const react = (announcement: string, symbol: string) => act<{ symbol: string | null }>("Announcement", announcement, "react", { symbol });
