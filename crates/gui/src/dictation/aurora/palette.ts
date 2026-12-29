import type { AppTheme, Rgb } from "../../components/ThinkingLine";

/** `#rrggbb`, from the foot of the landscape to its crest, and where a grain comes loose. */
export type Palette = readonly [foot: string, body: string, crest: string, loose: string];

export const ORIGINAL_PALETTE: Palette = ["#5685FF", "#A78BFA", "#F0ABFC", "#F8FAFF"];

/** Degrees of hue from the body to the foot and to the crest, as in the original. */
const SPREAD = 28;
/**
 * OKLCH lightness of each color. The accent decides only hue and chroma, so any
 * accent stands out from the composer: 3:1 or more, which the tests check.
 */
const LIGHTNESS = {
  dark: [0.68, 0.76, 0.86, 0.98],
  light: [0.56, 0.5, 0.43, 0.36],
} as const;
const MOST_CHROMA = 0.16;

/** The colors of the Aurora for the accent of the app. */
export function accentPalette({ accent, light }: AppTheme): Palette {
  const { chroma, hue } = chromaAndHue(accent);
  const vivid = Math.min(chroma * 1.3, MOST_CHROMA);
  const [foot, body, crest, loose] = LIGHTNESS[light ? "light" : "dark"];
  return [
    hexOf(foot, vivid, hue - SPREAD),
    hexOf(body, vivid, hue),
    hexOf(crest, vivid, hue + SPREAD),
    // Almost white in the dark.
    hexOf(loose, light ? vivid : vivid * 0.1, hue),
  ];
}

/** Red, green and blue of each color, from 0 to 1. */
export function colorStops(palette: Palette): Float32Array {
  return Float32Array.from(palette.flatMap((color) =>
    [1, 3, 5].map((at) => Number.parseInt(color.slice(at, at + 2), 16) / 255)));
}

// OKLab: https://bottosson.github.io/posts/oklab/

function chromaAndHue(rgb: Rgb) {
  const [r, g, b] = rgb.map((value) => (value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4)) as [number, number, number];
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  const across = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s;
  const down = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s;
  return { chroma: Math.hypot(across, down), hue: (Math.atan2(down, across) * 180) / Math.PI };
}

/** The color, with less chroma where sRGB does not have it. */
function hexOf(lightness: number, chroma: number, hue: number): string {
  const angle = (hue * Math.PI) / 180;
  const across = chroma * Math.cos(angle);
  const down = chroma * Math.sin(angle);
  const l = (lightness + 0.3963377774 * across + 0.2158037573 * down) ** 3;
  const m = (lightness - 0.1055613458 * across - 0.0638541728 * down) ** 3;
  const s = (lightness - 0.0894841775 * across - 1.291485548 * down) ** 3;
  const linear = [
    4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
    -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
    -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
  ];
  if (chroma > 0.001 && linear.some((value) => value < -0.0005 || value > 1.0005)) return hexOf(lightness, chroma * 0.95, hue);
  return `#${linear.map((value) => {
    const inside = Math.min(Math.max(value, 0), 1);
    const encoded = inside <= 0.0031308 ? inside * 12.92 : 1.055 * inside ** (1 / 2.4) - 0.055;
    return Math.round(encoded * 255).toString(16).padStart(2, "0");
  }).join("")}`;
}
