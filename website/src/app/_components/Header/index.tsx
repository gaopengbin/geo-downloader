"use client";
import { LocalizedContent, LanguageSwitch } from "@/app/_components/LocaleProvider";

import cn from "classnames";
import Link from "next/link";
import { Github } from "lucide-react";
import { useEffect, useState } from "react";

import Logo from "../Logo";
import AccountMenu from "./AccountMenu";
import MobileMenu, { type HeaderNavLink } from "./MobileMenu";
import { accountRequest, type GeoDAccount } from "@/lib/account";
import { subscribeAccountChanges } from "@/lib/account-events";
import { MAP_CREATION_VISIBLE, MAP_WORKSPACE_URL } from "@/lib/site";
import urls from "@/lib/urls";
import styles from "./styles.module.css";

interface HeaderProps extends React.HTMLProps<HTMLElement> {
  isHome?: boolean;
  appearance?: "default" | "space";
  product?: "geod" | "agent";
}

const productLinks: HeaderNavLink[] = [
  { content: "GeoD Agent", href: "/agent", badge: "新上线" },
  { content: "桌面端", href: "/#download" },
  { content: "浏览器版", href: "/browser" },
  { content: "CLI", href: "/cli" },
  { content: "MCP", href: "/mcp" },
  { content: "地图创作", href: MAP_WORKSPACE_URL, target: "_blank" },
  { content: "GitHub", href: "https://github.com/gaopengbin", target: "_blank", leadingIcon: <Github size={17} aria-hidden="true" /> },
].filter(link => MAP_CREATION_VISIBLE || link.href !== MAP_WORKSPACE_URL);

const Header: React.FC<HeaderProps> = ({ isHome, appearance = "default", product, className, ...rest }) => {
  const [user, setUser] = useState<GeoDAccount["user"] | undefined>(undefined);

  useEffect(() => {
    let active = true;
    let requestVersion = 0;
    const refresh = async () => {
      const version = ++requestVersion;
      try {
        const account = await accountRequest<GeoDAccount>("/api/account");
        if (active && version === requestVersion) setUser(account.user);
      } catch {
        if (active && version === requestVersion) setUser(current => current === undefined ? null : current);
      }
    };
    const onVisible = () => {
      if (document.visibilityState === "visible") void refresh();
    };
    void refresh();
    window.addEventListener("focus", refresh);
    const unsubscribe = subscribeAccountChanges(() => void refresh());
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      active = false;
      window.removeEventListener("focus", refresh);
      unsubscribe();
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, []);

  const guestLink: HeaderNavLink = { content: "登录 / 注册", href: "/login", isCta: true };
  const desktopLinks = user === null ? [...productLinks, guestLink] : productLinks;
  const mobileLinks = user === undefined ? productLinks : [...productLinks, user ? { content: "个人控制台", href: "/dashboard" } : guestLink];

  return (
    <LocalizedContent><header className={cn(styles.container, className)} {...rest}>
      <div className={styles.navbar}>
        <div className={styles.content}>
          <div className={cn(styles.logo, "z-10")}>
            <Link href={urls.getHomeUrl()}>
              <Logo product={product} appearance={appearance} />
            </Link>
          </div>
          <div className={styles.desktopNav}>
            <nav
              aria-label="Main"
              className={cn(styles.desktopLinks, "pointer-events-auto")}
            >
              {desktopLinks.map(
                ({
                  href,
                  target,
                  content,
                  className: linkClass,
                  leadingIcon,
                  isCta,
                  badge,
                }) => (
                  <a
                    key={content}
                    href={href}
                    target={target}
                    rel={target === "_blank" ? "noopener noreferrer" : undefined}
                    className={cn(
                      styles.link,
                      isCta && styles.ctaLinkOverride,
                      linkClass,
                    )}
                  >
                    {leadingIcon ? (
                      <span className="inline-flex items-center gap-2">
                        {leadingIcon}
                        <span>{content}</span>
                      </span>
                    ) : (
                      content
                    )}
                    {badge && <span className={styles.linkBadge}>{badge}</span>}
                  </a>
                ),
              )}
              {user === undefined && <span className={styles.authPlaceholder} aria-hidden="true" />}
            </nav>
          </div>
          <LanguageSwitch />
          {user && <AccountMenu user={user} onLoggedOut={() => setUser(null)} />}
          <MobileMenu isHome={isHome} links={mobileLinks} />
        </div>
      </div>
    </header></LocalizedContent>
  );
};

export default Header;
