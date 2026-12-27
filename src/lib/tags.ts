/** Tags as a person types them: "prod, api". */
export function parseTags(text: string): string[] {
  const seen = new Set<string>();
  return text
    .split(/[,，]/)
    .map((x) => x.trim())
    .filter((x) => x && !seen.has(x.toLowerCase()) && seen.add(x.toLowerCase()));
}

const same = (a: string, b: string) => a.trim().toLowerCase() === b.trim().toLowerCase();

export const hasTag = (tags: string[], tag: string) => tags.some((x) => same(x, tag));

/** Whether a snippet is for a host: it has one of the snippet's tags, or the snippet has none. */
export const isFor = (snippet: { tags?: string[] | null }, host: { tags: string[] }) => !snippet.tags?.length || snippet.tags.some((x) => hasTag(host.tags, x));
