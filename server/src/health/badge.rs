//! Deterministic SVG status images. The same spec, layout, style and theme
//! always give byte-identical output: no clocks, no randomness, fixed number
//! formatting, and text widths from a fixed table (with `textLength` so every
//! viewer's font lays out to the same width).

use std::fmt::Write;

/// What a badge says. The engine and the routes decide this; the renderer
/// only draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct BadgeSpec {
    pub label: String,
    pub message: String,
    pub tone: Tone,
    /// Extra facts for the expanded layout, e.g. ("tests", "212 passed").
    pub details: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Good,
    Fair,
    Warn,
    Caution,
    Bad,
    Info,
    Stale,
    Muted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Standard,
    Compact,
    Expanded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// Flat two-part badge with a status colour. The default.
    Technical,
    /// Monochrome outline; the words carry the status.
    Minimal,
    /// Rounded, with a status icon.
    Expressive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    Light,
    Dark,
}

impl Layout {
    pub fn parse(s: Option<&str>) -> Option<Self> {
        match s.unwrap_or("standard") {
            "standard" | "" => Some(Layout::Standard),
            "compact" => Some(Layout::Compact),
            "expanded" => Some(Layout::Expanded),
            _ => None,
        }
    }
}

impl Style {
    pub fn parse(s: Option<&str>) -> Option<Self> {
        match s.unwrap_or("technical") {
            "technical" | "flat" | "" => Some(Style::Technical),
            "minimal" | "monochrome" => Some(Style::Minimal),
            "expressive" => Some(Style::Expressive),
            _ => None,
        }
    }
}

impl Theme {
    pub fn parse(s: Option<&str>) -> Option<Self> {
        match s.unwrap_or("light") {
            "light" | "" => Some(Theme::Light),
            "dark" => Some(Theme::Dark),
            _ => None,
        }
    }
}

struct Palette {
    label_bg: &'static str,
    label_fg: &'static str,
    fg: &'static str,
    plain_bg: &'static str,
    plain_line: &'static str,
    plain_fg: &'static str,
    plain_muted: &'static str,
}

const LIGHT: Palette = Palette {
    label_bg: "#3d444d",
    label_fg: "#ffffff",
    fg: "#ffffff",
    plain_bg: "#ffffff",
    plain_line: "#d1d9e0",
    plain_fg: "#1f2328",
    plain_muted: "#59636e",
};

const DARK: Palette = Palette {
    label_bg: "#2a313c",
    label_fg: "#f0f6fc",
    fg: "#ffffff",
    plain_bg: "#0d1117",
    plain_line: "#3d444d",
    plain_fg: "#f0f6fc",
    plain_muted: "#9198a1",
};

/// Status colours. All carry white text at 11px with at least 4.5:1 contrast.
fn tone_color(t: Tone, theme: Theme) -> &'static str {
    match (theme, t) {
        (Theme::Light, Tone::Good) => "#1a7f37",
        (Theme::Light, Tone::Fair) => "#4d7c0f",
        (Theme::Light, Tone::Warn) => "#8a6100",
        (Theme::Light, Tone::Caution) => "#b35900",
        (Theme::Light, Tone::Bad) => "#cf222e",
        (Theme::Light, Tone::Info) => "#0969da",
        (Theme::Light, Tone::Stale) => "#6639ba",
        (Theme::Light, Tone::Muted) => "#59636e",
        (Theme::Dark, Tone::Good) => "#1f7a35",
        (Theme::Dark, Tone::Fair) => "#4a7310",
        (Theme::Dark, Tone::Warn) => "#845c00",
        (Theme::Dark, Tone::Caution) => "#a8530b",
        (Theme::Dark, Tone::Bad) => "#c42b2b",
        (Theme::Dark, Tone::Info) => "#1a64d6",
        (Theme::Dark, Tone::Stale) => "#7048c0",
        (Theme::Dark, Tone::Muted) => "#545d68",
    }
}

/// Verdana 11px advance widths for printable ASCII, in pixels.
const WIDTHS: [f64; 95] = [
    3.87, 4.33, 5.05, 9.0, 7.0, 11.84, 7.99, 2.95, 4.99, 4.99, 7.0, 9.0, 4.0, 4.99, 4.0,
    4.99, // ' '..'/'
    7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, // 0-9
    4.99, 4.99, 9.0, 9.0, 9.0, 6.0, 11.0, // : ; < = > ? @
    7.52, 7.54, 7.68, 8.48, 6.96, 6.32, 8.53, 8.27, 4.63, 5.0, 7.62, 6.12, 9.27, 8.23, 8.66, 6.63,
    8.66, 7.65, 7.52, 6.78, 8.05, 7.52, 10.88, 7.54, 6.77, 7.54, // A-Z
    4.99, 4.99, 4.99, 9.0, 7.0, 7.0, // [ \ ] ^ _ `
    6.61, 6.87, 5.73, 6.87, 6.64, 3.87, 6.87, 6.97, 3.02, 3.79, 6.51, 3.02, 10.71, 6.97, 6.68,
    6.87, 6.87, 4.69, 5.73, 4.33, 6.97, 6.51, 8.99, 6.51, 6.51, 5.78, // a-z
    6.98, 4.99, 6.98, 9.0, // { | } ~
];

pub fn text_width(s: &str, bold: bool) -> f64 {
    let w: f64 = s
        .chars()
        .map(|c| match c {
            ' '..='~' => WIDTHS[c as usize - 32],
            '·' | '•' => 4.0,
            '…' => 10.0,
            _ => 7.0,
        })
        .sum();
    if bold { w * 1.07 } else { w }
}

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// One decimal, no trailing ".0", so output never depends on float noise.
fn n(v: f64) -> String {
    let r = (v * 10.0).round() / 10.0;
    if r.fract() == 0.0 {
        format!("{}", r as i64)
    } else {
        format!("{r:.1}")
    }
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        let mut t: String = s.chars().take(max - 1).collect();
        t.push('…');
        t
    } else {
        s.to_string()
    }
}

const FONT: &str = "Verdana,Geneva,DejaVu Sans,sans-serif";
const PAD: f64 = 6.0;

fn text(out: &mut String, x: f64, y: f64, s: &str, fill: &str, bold: bool, anchor_middle: bool) {
    let w = text_width(s, bold);
    let _ = write!(
        out,
        r#"<text x="{}" y="{}" fill="{fill}"{}{} textLength="{}" lengthAdjust="spacingAndGlyphs">{}</text>"#,
        n(x),
        n(y),
        if anchor_middle {
            r#" text-anchor="middle""#
        } else {
            ""
        },
        if bold { r#" font-weight="bold""# } else { "" },
        n(w),
        esc(s)
    );
}

fn open(out: &mut String, w: f64, h: f64, title: &str) {
    let _ = write!(
        out,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}" role="img" aria-label="{t}"><title>{t}</title><g font-family="{FONT}" font-size="11">"#,
        w = n(w),
        h = n(h),
        t = esc(title),
    );
}

/// Glyph for the expressive style, drawn in a 12px box at (x, y).
fn icon(out: &mut String, tone: Tone, x: f64, y: f64, color: &str) {
    let path = match tone {
        Tone::Good | Tone::Fair => "M3.5 6.2l1.8 1.8 3.4-3.6",
        Tone::Bad => "M4 4l4 4M8 4l-4 4",
        Tone::Warn | Tone::Caution => "M6 3.4v3.4M6 8.6v.1",
        Tone::Info => "M6 3.6v2.6l1.6 1",
        Tone::Stale => "M3.6 6h4.8",
        Tone::Muted => "M4.5 4.6a1.6 1.6 0 1 1 1.5 2v.7M6 8.6v.1",
    };
    let _ = write!(
        out,
        r##"<g transform="translate({},{})"><circle cx="6" cy="6" r="6" fill="{color}"/><path d="{path}" fill="none" stroke="#ffffff" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></g>"##,
        n(x),
        n(y)
    );
}

pub fn render(spec: &BadgeSpec, layout: Layout, style: Style, theme: Theme) -> String {
    let p = if theme == Theme::Dark { &DARK } else { &LIGHT };
    let color = tone_color(spec.tone, theme);
    let label = clip(&spec.label, 60);
    let message = clip(&spec.message, 60);
    let title = format!("{label}: {message}");
    let mut out = String::with_capacity(1024);

    match layout {
        Layout::Compact => {
            // A dot and the message: fits in tables and tight rows.
            let tw = text_width(&message, false);
            let w = (8.0 + 8.0 + 5.0 + tw + PAD).ceil();
            let h = 18.0;
            open(&mut out, w, h, &title);
            let (bg, fg, dot, line) = match style {
                Style::Minimal => (p.plain_bg, p.plain_fg, p.plain_muted, Some(p.plain_line)),
                _ => (p.label_bg, p.label_fg, color, None),
            };
            let rx = if style == Style::Expressive { 9.0 } else { 3.0 };
            match line {
                Some(l) => {
                    let _ = write!(
                        out,
                        r#"<rect x="0.5" y="0.5" width="{}" height="{}" rx="{rx}" fill="{bg}" stroke="{l}"/>"#,
                        n(w - 1.0),
                        n(h - 1.0)
                    );
                }
                None => {
                    let _ = write!(
                        out,
                        r#"<rect width="{}" height="{}" rx="{rx}" fill="{bg}"/>"#,
                        n(w),
                        n(h)
                    );
                }
            }
            let _ = write!(out, r#"<circle cx="12" cy="9" r="4" fill="{dot}"/>"#);
            text(&mut out, 21.0, 13.0, &message, fg, false, false);
        }
        Layout::Standard => {
            let lw = (text_width(&label, false) + 2.0 * PAD).ceil();
            let bold = style == Style::Expressive;
            let icon_w = if style == Style::Expressive {
                16.0
            } else {
                0.0
            };
            let mw = (text_width(&message, bold) + 2.0 * PAD + icon_w).ceil();
            let w = lw + mw;
            let h = 20.0;
            open(&mut out, w, h, &title);
            match style {
                Style::Technical => {
                    let _ = write!(
                        out,
                        r#"<clipPath id="r"><rect width="{w}" height="20" rx="3"/></clipPath><g clip-path="url(#r)"><rect width="{lw}" height="20" fill="{lbg}"/><rect x="{lw}" width="{mw}" height="20" fill="{color}"/></g>"#,
                        w = n(w),
                        lw = n(lw),
                        mw = n(mw),
                        lbg = p.label_bg,
                    );
                    text(&mut out, lw / 2.0, 14.0, &label, p.label_fg, false, true);
                    text(&mut out, lw + mw / 2.0, 14.0, &message, p.fg, false, true);
                }
                Style::Minimal => {
                    let _ = write!(
                        out,
                        r#"<rect x="0.5" y="0.5" width="{}" height="19" rx="3" fill="{}" stroke="{}"/><path d="M{} 1v18" stroke="{}"/>"#,
                        n(w - 1.0),
                        p.plain_bg,
                        p.plain_line,
                        n(lw),
                        p.plain_line
                    );
                    text(&mut out, lw / 2.0, 14.0, &label, p.plain_muted, false, true);
                    text(
                        &mut out,
                        lw + mw / 2.0,
                        14.0,
                        &message,
                        p.plain_fg,
                        false,
                        true,
                    );
                }
                Style::Expressive => {
                    let _ = write!(
                        out,
                        r#"<clipPath id="r"><rect width="{w}" height="20" rx="10"/></clipPath><g clip-path="url(#r)"><rect width="{lw}" height="20" fill="{lbg}"/><rect x="{lw}" width="{mw}" height="20" fill="{color}"/></g>"#,
                        w = n(w),
                        lw = n(lw),
                        mw = n(mw),
                        lbg = p.label_bg,
                    );
                    let _ = write!(
                        out,
                        r##"<circle cx="{}" cy="10" r="6" fill="#ffffff" fill-opacity="0.22"/>"##,
                        n(lw + PAD + 6.0)
                    );
                    icon(&mut out, spec.tone, lw + PAD, 4.0, "none");
                    text(
                        &mut out,
                        lw / 2.0 + 1.0,
                        14.0,
                        &label,
                        p.label_fg,
                        false,
                        true,
                    );
                    text(
                        &mut out,
                        lw + icon_w + (mw - icon_w) / 2.0,
                        14.0,
                        &message,
                        p.fg,
                        true,
                        true,
                    );
                }
            }
        }
        Layout::Expanded => {
            // A small card: label and status on top, facts below.
            let details: Vec<String> = spec
                .details
                .iter()
                .take(5)
                .map(|(k, v)| clip(&format!("{k} {v}"), 40))
                .collect();
            let line = details.join("  ·  ");
            let head_w = text_width(&label, true) + 14.0 + text_width(&message, true) + 2.0 * PAD;
            let w = (head_w.max(text_width(&line, false)) + 2.0 * 12.0)
                .max(160.0)
                .ceil();
            let h = if details.is_empty() { 36.0 } else { 52.0 };
            open(&mut out, w, h, &title);
            let (bg, fg, muted, stroke) = (p.plain_bg, p.plain_fg, p.plain_muted, p.plain_line);
            let rx = if style == Style::Expressive {
                10.0
            } else {
                6.0
            };
            let _ = write!(
                out,
                r#"<rect x="0.5" y="0.5" width="{}" height="{}" rx="{rx}" fill="{bg}" stroke="{stroke}"/>"#,
                n(w - 1.0),
                n(h - 1.0)
            );
            text(&mut out, 12.0, 22.0, &label, fg, true, false);
            let pill_w = (text_width(&message, true) + 2.0 * PAD).ceil();
            let px = w - 12.0 - pill_w;
            match style {
                Style::Minimal => {
                    let _ = write!(
                        out,
                        r#"<rect x="{}" y="9.5" width="{}" height="17" rx="8.5" fill="none" stroke="{stroke}"/>"#,
                        n(px),
                        n(pill_w)
                    );
                    text(&mut out, px + pill_w / 2.0, 22.0, &message, fg, true, true);
                }
                _ => {
                    let _ = write!(
                        out,
                        r#"<rect x="{}" y="9" width="{}" height="18" rx="{}" fill="{color}"/>"#,
                        n(px),
                        n(pill_w),
                        if style == Style::Expressive { "9" } else { "3" }
                    );
                    text(
                        &mut out,
                        px + pill_w / 2.0,
                        22.0,
                        &message,
                        p.fg,
                        true,
                        true,
                    );
                }
            }
            if !details.is_empty() {
                let _ = write!(
                    out,
                    r#"<path d="M12 34.5H{}" stroke="{stroke}"/>"#,
                    n(w - 12.0)
                );
                text(&mut out, 12.0, 46.0, &line, muted, false, false);
            }
        }
    }
    out.push_str("</g></svg>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> BadgeSpec {
        BadgeSpec {
            label: "health".into(),
            message: "passing".into(),
            tone: Tone::Good,
            details: vec![
                ("tests".into(), "212 passed".into()),
                ("coverage".into(), "84.2%".into()),
            ],
        }
    }

    const LAYOUTS: [Layout; 3] = [Layout::Standard, Layout::Compact, Layout::Expanded];
    const STYLES: [Style; 3] = [Style::Technical, Style::Minimal, Style::Expressive];
    const THEMES: [Theme; 2] = [Theme::Light, Theme::Dark];

    #[test]
    fn same_input_same_bytes() {
        for l in LAYOUTS {
            for s in STYLES {
                for t in THEMES {
                    let a = render(&spec(), l, s, t);
                    let b = render(&spec(), l, s, t);
                    assert_eq!(a, b);
                    assert!(a.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
                    assert!(a.ends_with("</svg>"));
                    assert!(a.contains("<title>health: passing</title>"));
                }
            }
        }
    }

    #[test]
    fn text_is_escaped_and_nothing_executable_gets_in() {
        let mut s = spec();
        s.label = "<script>alert(1)</script>".into();
        s.message = "\"onload=x".into();
        for l in LAYOUTS {
            let svg = render(&s, l, Style::Technical, Theme::Light);
            assert!(!svg.contains("<script"), "{svg}");
            assert!(!svg.contains("\"onload"), "{svg}");
        }
    }

    #[test]
    fn width_grows_with_text_and_themes_differ() {
        let short = render(&spec(), Layout::Standard, Style::Technical, Theme::Light);
        let mut long = spec();
        long.message = "212 passed, 3 failed".into();
        let long = render(&long, Layout::Standard, Style::Technical, Theme::Light);
        let width = |s: &str| {
            s.split("width=\"")
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap()
                .parse::<f64>()
                .unwrap()
        };
        assert!(width(&long) > width(&short));
        assert_ne!(
            render(&spec(), Layout::Standard, Style::Technical, Theme::Dark),
            short
        );
    }

    #[test]
    fn parse_presentation_options() {
        assert_eq!(Layout::parse(None), Some(Layout::Standard));
        assert_eq!(Layout::parse(Some("expanded")), Some(Layout::Expanded));
        assert_eq!(Layout::parse(Some("huge")), None);
        assert_eq!(Style::parse(Some("monochrome")), Some(Style::Minimal));
        assert_eq!(Theme::parse(Some("dark")), Some(Theme::Dark));
    }

    #[test]
    fn numbers_are_stable() {
        assert_eq!(n(12.0), "12");
        assert_eq!(n(12.04), "12");
        assert_eq!(n(12.06), "12.1");
    }
}
