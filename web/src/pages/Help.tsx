import { Link, NavLink, Navigate, useParams } from "react-router-dom";
import ReactMarkdown, { defaultUrlTransform } from "react-markdown";
import remarkGfm from "remark-gfm";
import { ArrowLeft, ArrowRight } from "lucide-react";

// The usage guide lives in src/guide/ as Markdown so it reads well on GitHub
// too. Chapters are "<n>-<slug>.md", shown in number order.
const files = import.meta.glob("../guide/*.md", { query: "?raw", import: "default", eager: true }) as Record<string, string>;

export const CHAPTERS = Object.entries(files)
  .map(([path, text]) => {
    const m = /\/(\d+)-([a-z0-9-]+)\.md$/.exec(path);
    if (!m) return null;
    const title = /^# (.+)$/m.exec(text)?.[1] ?? m[2];
    return { n: Number(m[1]), slug: m[2], title, body: text.replace(/^# .+\n+/, "") };
  })
  .filter((c): c is NonNullable<typeof c> => c !== null)
  .sort((a, b) => a.n - b.n);

/** Links between chapters ("2-everyday.md") become app routes. */
function chapterHref(href: string | undefined) {
  const m = href && /^(\d+)-([a-z0-9-]+)\.md$/.exec(href);
  return m ? `/help/${m[2]}` : null;
}

/** Images point at public/guide/ from the Markdown; serve them from /guide/. */
function imageSrc(src: string | undefined) {
  const m = src && /(?:^|\/)public\/guide\/([a-z0-9-]+\.png)$/.exec(src);
  return m ? `/guide/${m[1]}` : null;
}

export function Help() {
  const { slug } = useParams();
  const i = CHAPTERS.findIndex((c) => c.slug === slug);
  if (!slug) return <Navigate to={`/help/${CHAPTERS[0].slug}`} replace />;
  if (i < 0) return <Navigate to="/help" replace />;
  const c = CHAPTERS[i];
  const prev = CHAPTERS[i - 1];
  const next = CHAPTERS[i + 1];
  return (
    <div className="page help-page">
      <nav className="help-toc" aria-label="Guide chapters">
        <p className="help-toc-title">Usage guide</p>
        <ol>
          {CHAPTERS.map((x) => (
            <li key={x.slug}>
              <NavLink to={`/help/${x.slug}`} className="help-toc-link">
                <span className="help-toc-n num">{x.n}</span>
                {x.title}
              </NavLink>
            </li>
          ))}
        </ol>
      </nav>
      <article className="help-body">
        <p className="cell-sub">
          Part {c.n} of {CHAPTERS.length}
        </p>
        <h1 className="help-title">{c.title}</h1>
        <div className="prose help-prose">
          <ReactMarkdown
            remarkPlugins={[remarkGfm]}
            urlTransform={defaultUrlTransform}
            components={{
              a: ({ href, children }) => {
                const to = chapterHref(href);
                return to ? (
                  <Link to={to}>{children}</Link>
                ) : (
                  <a href={href} target="_blank" rel="noopener noreferrer">
                    {children}
                  </a>
                );
              },
              img: ({ src, alt }) => {
                const s = imageSrc(typeof src === "string" ? src : undefined);
                // Click a picture to see it full size in a new tab.
                return s ? (
                  <a href={s} target="_blank" rel="noopener" className="help-shot-link" title="Open full size">
                    <img className="help-shot" src={s} alt={alt ?? ""} loading="lazy" />
                  </a>
                ) : null;
              },
            }}
          >
            {c.body}
          </ReactMarkdown>
        </div>
        <nav className="help-pager" aria-label="Next and previous">
          {prev ? (
            <Link to={`/help/${prev.slug}`} className="help-pager-link">
              <ArrowLeft size={16} aria-hidden />
              <span>
                <span className="cell-sub">Previous</span>
                {prev.title}
              </span>
            </Link>
          ) : (
            <span />
          )}
          {next && (
            <Link to={`/help/${next.slug}`} className="help-pager-link is-next">
              <span>
                <span className="cell-sub">Next</span>
                {next.title}
              </span>
              <ArrowRight size={16} aria-hidden />
            </Link>
          )}
        </nav>
      </article>
    </div>
  );
}
