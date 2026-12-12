/** One run of words in a word-level comparison of two texts. */
export interface Part {
  kind: "same" | "added" | "removed";
  text: string;
}

/** Above this many word pairs, the changed middle is shown as one replacement. */
const MAX_CELLS = 2_000_000;

// Words, runs of spaces and runs of punctuation, so "licence," matches "licence".
const words = (t: string) => t.split(/(\s+|[^\p{L}\p{N}\s]+)/u).filter((w) => w !== "");

function push(out: Part[], kind: Part["kind"], text: string) {
  if (!text) return;
  const last = out[out.length - 1];
  if (last && last.kind === kind) last.text += text;
  else out.push({ kind, text });
}

/** What changed from `before` to `after`, word by word (whitespace kept). */
export function diffWords(before: string, after: string): Part[] {
  const a = words(before);
  const b = words(after);
  let start = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) start++;
  let endA = a.length;
  let endB = b.length;
  while (endA > start && endB > start && a[endA - 1] === b[endB - 1]) {
    endA--;
    endB--;
  }
  const out: Part[] = [];
  push(out, "same", a.slice(0, start).join(""));
  const x = a.slice(start, endA);
  const y = b.slice(start, endB);
  if (x.length * y.length > MAX_CELLS) {
    push(out, "removed", x.join(""));
    push(out, "added", y.join(""));
  } else {
    // Longest common subsequence, filled from the end.
    const w = y.length + 1;
    const len = new Uint32Array((x.length + 1) * w);
    for (let i = x.length - 1; i >= 0; i--) {
      for (let j = y.length - 1; j >= 0; j--) {
        len[i * w + j] = x[i] === y[j] ? len[(i + 1) * w + j + 1] + 1 : Math.max(len[(i + 1) * w + j], len[i * w + j + 1]);
      }
    }
    let i = 0;
    let j = 0;
    while (i < x.length && j < y.length) {
      if (x[i] === y[j]) {
        push(out, "same", x[i]);
        i++;
        j++;
      } else if (len[(i + 1) * w + j] >= len[i * w + j + 1]) {
        push(out, "removed", x[i++]);
      } else {
        push(out, "added", y[j++]);
      }
    }
    push(out, "removed", x.slice(i).join(""));
    push(out, "added", y.slice(j).join(""));
  }
  push(out, "same", a.slice(endA).join(""));
  return out;
}
