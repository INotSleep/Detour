/** What a terminal is shown in when no font is chosen, or the chosen one isn't on this computer. */
const USUAL = '"JetBrains Mono", "Cascadia Mono", "SF Mono", Menlo, Consolas, monospace';

/** The font stack of a terminal: the family chosen in settings ("" for none), then the usual ones. */
export const terminalFont = (family: string) => (family ? `"${family.replace(/["\\]/g, "")}", ${USUAL}` : USUAL);
