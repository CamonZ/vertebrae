export const splitTokens = (text: string): string[] =>
  text.split(/[\n,]/).map((token) => token.trim()).filter(Boolean);

export const addTokens = (tokens: readonly string[], text: string): string[] =>
  [...new Set([...tokens, ...splitTokens(text)])];
