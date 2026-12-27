export const APP_URL = "https://geod.laogao.xyz";
export const SITE_URL = "https://geod.laogao.xyz";
export const SITE_URL_OBJECT = new URL(SITE_URL);
export const AGENT_POSTER = "/geod-site/agent/demo-poster-20261008-v6.jpg?v=g1";

export function brandIcons(product: "geod" | "agent") {
  const base = "/geod-site/g/" + product;
  return {
    icon: [
      { url: base + "-32.png", type: "image/png", sizes: "32x32" },
      { url: base + "-small.svg", type: "image/svg+xml", sizes: "any" },
    ],
    shortcut: base + ".ico",
    apple: [{ url: base + "-180.png", sizes: "180x180", type: "image/png" }],
  };
}
export const MAP_WORKSPACE_URL = "/geod/workspace";
// Temporary product visibility only; existing workspaces and account data remain available.
export const MAP_CREATION_VISIBLE = false;
