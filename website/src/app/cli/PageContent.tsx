import { LocalizedContent } from "@/app/_components/LocaleProvider";
import type { Metadata } from "next";
import Link from "next/link";
import { ArrowRight, ArrowUpRight, Download, Terminal } from "lucide-react";
import Background from "../_components/Background";
import { TrackedInstallLink } from "../_components/ProductAnalytics";
import Footer from "../_components/Footer";
import Header from "../_components/Header";
import ApplicationLink from "../_components/ApplicationLink";
import page from "../geod-page.module.css";
import CodeBlock from "../tools/CodeBlock";
import styles from "../tools/tools.module.css";

export const metadata: Metadata = {
  title: "GeoD CLI｜独立的命令行影像下载工具",
  description: "安装 GeoD CLI，选择内置图源、注册自定义图源，在本机下载多级影像与离线瓦片包。",
  alternates: { canonical: "/cli" },
};

const cliInstall = "npm install -g https://laogao.xyz/geod-cli/geod-cli-0.4.0.tgz\ngeod --version";
const cliAuth = "geod auth status\ngeod auth login  # 下载 6 级及以上时，在浏览器完成授权";
const cliSources = "geod sources list\ngeod sources default --id nasa_gibs_blue_marble\ngeod sources register --id my_tiles --name 我的图源 --url 'https://example.com/{z}/{x}/{y}.png' --attribution 数据提供方 --max-zoom 18\ngeod sources probe --id my_tiles --zoom 5 --x 26 --y 12";
const cliRequest = `{
  "schemaVersion": "1.0",
  "name": "Blue Marble 多级影像示例",
  "bounds": [116.3, 39.8, 116.5, 40.0],
  "imagery": {
    "sourceId": "nasa_gibs_blue_marble",
    "zoom": 5,
    "zoomLevels": [5, 6],
    "format": "geotiff",
    "compression": "deflate",
    "buildPyramid": true,
    "generateSidecars": true,
    "concurrency": 4
  }
}`;
const cliWorkflow = "geod plan --request .\\imagery.json\nif ($LASTEXITCODE -ne 0) { throw '请求校验失败' }\n$bundle = Join-Path (Get-Location) ('imagery-' + (Get-Date -Format 'yyyyMMdd-HHmmss'))\ngeod fetch --request .\\imagery.json --out $bundle --work-dir .\\imagery-cache\nif ($LASTEXITCODE -ne 0) { throw '下载失败' }\ngeod inspect --bundle $bundle\nif ($LASTEXITCODE -ne 0) { throw '成果校验失败' }";

export default function CliPage() {
  return (<LocalizedContent>
    <>
      <Background sticky />
      <Header />
      <main className={`${page.page} ${styles.toolsPage}`}>
        <div className={page.container}>
          <header className={`${page.head} ${styles.compactHead}`}>
            <span className={page.eyebrow}>GEOD / COMMAND LINE</span>
            <h1 className={page.title}>GeoD CLI</h1>
            <p className={page.lead}>在终端独立规划、下载和校验地理数据，按需接入自己的脚本与工作流。</p>
            <div className={page.toolbar}>
              <a className={styles.heroPrimary} href="#install">安装 CLI</a>
              <a href="#sources">选择图源</a>
              <a href="#example">查看命令示例</a>
              <Link href="/">返回官网首页</Link>
            </div>
          </header>

          <div className={styles.content}>
            <section id="install" className={styles.toolSection} aria-labelledby="cli-title">
              <div className={styles.sectionHeading}>
                <span className={styles.icon}><Terminal size={23} strokeWidth={1.8} aria-hidden="true" /></span>
                <div>
                  <span className={styles.kicker}>INSTALL / WINDOWS X64</span>
                  <h2 id="cli-title">安装 GeoD CLI</h2>
                </div>
                <span className={styles.version}>0.4.0 · Windows x64</span>
              </div>
              <p className={styles.description}>
                选择内置图源或注册自己的授权图源，在本机下载多级影像，输出 GeoTIFF、PNG/JPEG、原始瓦片、MBTiles 或 GeoPackage；支持叠加、裁剪、金字塔、辅助文件和断点续传。
                安装程序或便携包无需 Node.js；通过 npm 安装发布包需要 Node.js 18+。
              </p>
              <p className={styles.description}>未登录可下载 0–5 级瓦片；任务包含 6 级及以上时，先用自己的 GeoD 账号完成浏览器授权。授权后下载仍在本机进行。</p>
                <CodeBlock text={cliInstall} label="PowerShell · 在线安装 0.4.0" trackInstall />
                <CodeBlock text={cliAuth} label="GeoD 账号授权 · 高级别下载" />
              <div className={styles.linkRow}>
                <TrackedInstallLink artifact="cli" channel="github" className={styles.primaryLink} href="https://github.com/gaopengbin/geo-downloader/releases/tag/geod-cli-v0.4.0" target="_blank" rel="noopener noreferrer">
                  <Download size={17} aria-hidden="true" /> 下载 Windows 安装包与便携版
                </TrackedInstallLink>
                <TrackedInstallLink artifact="cli" channel="mirror" href="https://laogao.xyz/geod-cli/geod-cli-0.4.0.tgz" target="_blank" rel="noopener noreferrer">CLI 0.4.0 安装包 <ArrowUpRight size={15} aria-hidden="true" /></TrackedInstallLink>
                <a href="https://github.com/gaopengbin/geo-downloader/releases/download/geod-cli-v0.4.0/CLI-SHA256SUMS.txt" target="_blank" rel="noopener noreferrer">校验文件 <ArrowUpRight size={15} aria-hidden="true" /></a>
                <a href="#example">命令与示例 <ArrowRight size={15} aria-hidden="true" /></a>
              </div>
            </section>

            <section id="sources" className={styles.toolSection} aria-labelledby="sources-title">
              <div className={styles.sectionHeading}>
                <span className={styles.icon}><Terminal size={23} strokeWidth={1.8} aria-hidden="true" /></span>
                <div>
                  <span className={styles.kicker}>SOURCES / LOCAL</span>
                  <h2 id="sources-title">选择与注册图源</h2>
                </div>
              </div>
              <p className={styles.description}>
                内置目录可直接选择；自定义图源注册在当前用户电脑上，不依赖桌面端，也不会上传到 GeoD。
                注册时提供图源许可、URL 模板和署名，探测命令只请求一张瓦片。标准 OSM 公共瓦片不能用于离线批量下载。
              </p>
              <p className={styles.description}>查询 Wayback 历史版本，按区域对比影像拍摄日期和来源。发布日与拍摄日可能不同。</p>
              <CodeBlock text={"geod wayback versions --limit 8\ngeod wayback scan --bounds 116.3,39.9,116.301,39.901 --zoom 17 --limit 3"} label="Wayback 历史影像" />
              <CodeBlock text={cliSources} label="PowerShell · 图源管理" />
            </section>

            <section id="example" className={styles.toolSection} aria-labelledby="example-title">
              <div className={styles.sectionHeading}>
                <span className={styles.icon}><Download size={23} strokeWidth={1.8} aria-hidden="true" /></span>
                <div>
                  <span className={styles.kicker}>CLI / QUICK START</span>
                  <h2 id="example-title">独立运行下载任务</h2>
                </div>
              </div>
              <p className={styles.description}>
                将下面的请求保存为 <code>imagery.json</code>，依次规划、下载和检查成果。
                示例从 NASA GIBS 获取两个级别的影像；请按数据源授权和服务限制使用。输出目录必须是新目录，缓存目录可在重试时复用。
              </p>
              <CodeBlock text={cliRequest} label="imagery.json" />
              <CodeBlock text={cliWorkflow} label="PowerShell · 下载与校验" />
              <p className={styles.description}>
                下载成功后，目录中会生成数据文件和 <code>manifest.json</code>。请检查其中的来源、范围、质量及警告；
                <code>plan</code> 的估算结果不能证明数据源当前可用。
              </p>
            </section>
          </div>
        </div>
      </main>
      <div className="mx-auto max-w-[1100px] px-6 pb-12 text-sm text-muted-foreground">接入时遇到问题？<ApplicationLink product="cli" className="ml-2 text-primary">告诉我们你的 CLI 使用场景</ApplicationLink></div>
      <Footer />
    </>
  </LocalizedContent>);
}
