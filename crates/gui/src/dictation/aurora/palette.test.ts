import { describe, expect, it } from "vitest";
import { accentPalette, colorStops, ORIGINAL_PALETTE, type Palette } from "./palette";

type Channels = [number, number, number];

const luminance = (color: string) => {
  const [r, g, b] = [1, 3, 5].map((at) => {
    const value = Number.parseInt(color.slice(at, at + 2), 16) / 255;
    return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
  }) as Channels;
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
const contrast = (one: string, other: string) => {
  const [low, high] = [luminance(one), luminance(other)].sort((a, b) => a - b) as [number, number];
  return (high + 0.05) / (low + 0.05);
};

/** A full turn of saturated hues, a pale one and a gray. */
const ACCENTS: Channels[] = [
  ...Array.from({ length: 36 }, (_, step): Channels => {
    const channel = (shift: number) => 0.5 + 0.5 * Math.cos(((step * 10 + shift) * Math.PI) / 180);
    return [channel(0), channel(-120), channel(120)];
  }),
  [0.9, 0.85, 0.8],
  [0.5, 0.5, 0.5],
];
/** --color-bg-3 in the dark and --color-bg-2 in the light: no composer is closer to the palette. */
const SURFACES = { dark: "#303030", light: "#e2ddd4" };

describe.each(["dark", "light"] as const)("on the %s theme", (theme) => {
  it("stands out from the composer with any accent", () => {
    for (const accent of ACCENTS) {
      const palette = accentPalette({ accent, light: theme === "light" });
      for (const color of palette) {
        expect(color).toMatch(/^#[0-9a-f]{6}$/);
        expect(contrast(color, SURFACES[theme]), `${color} for ${accent.join()}`).toBeGreaterThanOrEqual(3);
      }
    }
  });
});

it("follows the hue of the accent", () => {
  const strongest = ([, body]: Palette) => {
    const channels = [...colorStops([body, body, body, body]).slice(0, 3)];
    return channels.indexOf(Math.max(...channels));
  };
  for (const light of [true, false])
    [[1, 0.2, 0.2], [0.1, 0.8, 0.3], [0.2, 0.3, 1]].forEach((accent, channel) => {
      expect(strongest(accentPalette({ accent: accent as Channels, light }))).toBe(channel);
    });
});

it("stays gray for a gray accent", () => {
  const [r, g, b] = colorStops(accentPalette({ accent: [0.5, 0.5, 0.5], light: false })) as unknown as Channels;
  expect(Math.max(r, g, b) - Math.min(r, g, b)).toBeLessThan(0.01);
});

it("gives the shader one channel after another", () => {
  expect([...colorStops(ORIGINAL_PALETTE)].slice(0, 3).map((value) => Math.round(value * 255))).toEqual([0x56, 0x85, 0xff]);
});
