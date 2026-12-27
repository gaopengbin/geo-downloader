import type { MetadataRoute } from "next";

export default function manifest(): MetadataRoute.Manifest {
  return {
    name: "GeoD - GIS 桌面数据工作台",
    short_name: "GeoD",
    description: "面向 GIS 工作流的开源桌面数据工具。",
    start_url: "/",
    display: "standalone",
    background_color: "#ffffff",
    theme_color: "#2563eb",
    icons: [
      { src: "/geod-site/g/geod-192.png", sizes: "192x192", type: "image/png" },
      { src: "/geod-site/g/geod-512.png", sizes: "512x512", type: "image/png" },
      { src: "/geod-site/g/geod.svg", sizes: "any", type: "image/svg+xml" },
    ],
  };
}
