import { diffWords, type Part } from "./diff";

/** A run of a comparison, bold or not, with the `**` marks taken out. */
export interface StyledPart extends Part {
  strong: boolean;
}

// What a character is; 0 is plain text.
const BOLD = 1;
const MARK = 2;

// `**bold**`, by CommonMark's rules for where a mark may open and close.
// Code spans and escaped characters are matched first so marks inside them
// stay as typed; a run of backticks that closes nothing is passed over whole.
// A bold run never crosses a blank line. Bold around code or italics stays
// as typed too.
const BOLD_RUN =
  /\\[\s\S]|(`+)(?!`)(?:(?!\n[ \t\r]*\n)[\s\S])*?(?<!`)\1(?!`)|`+|(?<!\*)\*\*(?![\s*])(?:(?<=(?:^|[\s\p{P}\p{S}])\*\*)|(?![\p{P}\p{S}]))((?:(?!\n[ \t\r]*\n)[^*`\\])+?)(?<!\s)\*\*(?!\*)(?:(?<![\p{P}\p{S}]\*\*)|(?=$|[\s\p{P}\p{S}]))/gu;

/** For every character: plain, bold, or part of a `**` mark. */
function boldMap(text: string): Uint8Array {
  const map = new Uint8Array(text.length);
  for (const m of text.matchAll(BOLD_RUN)) {
    if (m[2] === undefined) continue;
    const end = m.index + m[0].length;
    map.fill(MARK, m.index, end).fill(BOLD, m.index + 2, end - 2);
  }
  return map;
}

/**
 * `diffWords`, showing bold as bold instead of as `**`. A word that only
 * became bold, or stopped being bold, shows as removed and added again. Other
 * Markdown (a link's address, a list mark) stays as typed. Two texts that
 * differ never look the same.
 */
export function diffMarkdown(before: string, after: string): StyledPart[] {
  const was = boldMap(before);
  const now = boldMap(after);
  const out: StyledPart[] = [];
  const push = (kind: Part["kind"], text: string, style: number) => {
    if (style === MARK || !text) return;
    const strong = style === BOLD;
    const last = out[out.length - 1];
    if (last && last.kind === kind && last.strong === strong) last.text += text;
    else out.push({ kind, text, strong });
  };
  let i = 0;
  let j = 0;
  for (const { kind, text } of diffWords(before, after)) {
    let at = 0;
    while (at < text.length) {
      // The longest run of this part with one style on each side.
      const a = kind === "added" ? -1 : was[i];
      const b = kind === "removed" ? -1 : now[j];
      let n = 1;
      while (at + n < text.length && (a < 0 || was[i + n] === a) && (b < 0 || now[j + n] === b)) n++;
      const run = text.slice(at, at + n);
      if (kind === "same" && a === b) push("same", run, a);
      else {
        if (a >= 0) push("removed", run, a);
        if (b >= 0) push("added", run, b);
      }
      if (a >= 0) i += n;
      if (b >= 0) j += n;
      at += n;
    }
  }
  return out;
}
