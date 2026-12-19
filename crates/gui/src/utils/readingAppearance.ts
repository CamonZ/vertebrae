export const TEXT_SIZE_PRESETS = [
  { value: "smaller", label: "Smaller", percent: 85 },
  { value: "small", label: "Small", percent: 92 },
  { value: "default", label: "Default", percent: 100 },
  { value: "medium", label: "Medium", percent: 108 },
  { value: "large", label: "Large", percent: 115 },
  { value: "larger", label: "Larger", percent: 122 },
  { value: "extra-large", label: "Extra large", percent: 130 },
] as const;

export const MIN_TEXT_SIZE_PERCENT = 75;
export const MAX_TEXT_SIZE_PERCENT = 150;
export type TextSize = (typeof TEXT_SIZE_PRESETS)[number]["value"] | number;

export const isTextSizePercent = (value: unknown): value is number =>
  typeof value === "number" &&
  Number.isInteger(value) &&
  value >= MIN_TEXT_SIZE_PERCENT &&
  value <= MAX_TEXT_SIZE_PERCENT;

export const resolveTextSize = (value: unknown): TextSize =>
  isTextSizePercent(value) ? value : (TEXT_SIZE_PRESETS.find((p) => p.value === value)?.value ?? "default");

export const textSizePercent = (size: TextSize): number =>
  typeof size === "number" ? size : (TEXT_SIZE_PRESETS.find((p) => p.value === size)?.percent ?? 100);

const LEGACY_READING_PERCENT = new Map<unknown, number>([
  ["smaller", 85],
  ["small", 95],
  ["default", 100],
  ["medium", 108],
  ["large", 115],
  ["larger", 122],
  ["extra-large", 130],
]);

export function migrateLegacyTextSize(readingTextSize: unknown, density: unknown): TextSize {
  const reading = isTextSizePercent(readingTextSize) ? readingTextSize : LEGACY_READING_PERCENT.get(readingTextSize);
  if (reading !== undefined && reading !== 100) {
    return TEXT_SIZE_PRESETS.find((p) => p.percent === reading)?.value ?? reading;
  }
  return density === "comfortable" ? "medium" : density === "compact" ? "small" : "default";
}

export const TYPEFACE_ROLES = [
  { id: "sans", label: "Interface" },
  { id: "prose", label: "Reading text" },
  { id: "serif", label: "Display titles" },
  { id: "mono", label: "Code and data" },
] as const;

type TypefaceRole = (typeof TYPEFACE_ROLES)[number]["id"];
export type CustomTypefaces = Partial<Record<TypefaceRole, string>>;

export function resolveCustomTypefaces(value: unknown): CustomTypefaces {
  if (!value || typeof value !== "object") return {};
  const fonts: CustomTypefaces = {};
  for (const { id } of TYPEFACE_ROLES) {
    const entry = (value as Record<string, unknown>)[id];
    if (typeof entry !== "string") continue;
    const name = entry.trim();
    if (name && name.length <= 100 && !Array.from(name).some((c) => c < " " || c === "\u007f")) {
      fonts[id] = name;
    }
  }
  return fonts;
}
