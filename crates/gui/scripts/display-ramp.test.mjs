import assert from "node:assert/strict";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { element, loadCascade, resolveStyles } from "./css-cascade.mjs";

const cascade = loadCascade(fileURLToPath(new URL("../src/index.css", import.meta.url)));

const HDR_SCREEN = "@media (dynamic-range: high)";
const WIDE_GAMUT = "@media (color-gamut: p3)";
const MIN_TEXT_CONTRAST = 4.5;
const ROUNDING = 1e-6;

const RAMP = [
  "--color-bg",
  "--color-bg-1",
  "--color-bg-2",
  "--color-bg-3",
  "--color-bg-4",
  "--color-bg-hover",
  "--color-bg-hover-raised",
];

const ROLES = [
  "--surface-chrome",
  "--surface-content",
  "--surface-raised",
  "--color-selection",
  "--color-selection-raised",
  "--color-line",
  "--color-line-soft",
  "--color-line-strong",
  "--color-disabled-bg",
  "--color-disabled-border",
  "--color-user-message-bg",
  "--color-user-message-border",
];

const HDR_RAMP = {
  "--color-bg": "#0a0a0a",
  "--color-bg-1": "#111111",
  "--color-bg-2": "#161616",
  "--color-bg-3": "#1f1f1f",
  "--color-bg-4": "#2a2a2a",
  "--color-bg-hover": "rgba(244, 241, 236, 0.04)",
  "--color-bg-hover-raised": "color-mix(in oklch, #f4f1ec 8%, transparent)",
  "--surface-chrome": "#0a0a0a",
  "--surface-content": "#111111",
  "--surface-raised": "#161616",
  "--color-selection": "#1f1f1f",
  "--color-selection-raised": "#2a2a2a",
  "--color-line": "#1f1f1f",
  "--color-line-soft": "#161616",
  "--color-line-strong": "#2a2a2a",
  "--color-disabled-bg": "#1f1f1f",
  "--color-disabled-border": "#2a2a2a",
  "--color-user-message-bg": "#1f1f1f",
  "--color-user-message-border": "#1f1f1f",
};

const TEXT = ["--color-fg", "--color-fg-soft", "--color-fg-mute", "--color-fg-faint"];

const TEXT_BACKDROPS = [
  ["chrome", "--surface-chrome"],
  ["content", "--surface-content"],
  ["raised", "--surface-raised"],
  ["selection", "--color-selection"],
  ["selection on raised", "--color-selection-raised"],
  ["row hover on chrome", "--surface-chrome", "--color-bg-hover"],
  ["row hover on content", "--surface-content", "--color-bg-hover"],
  ["raised hover", "--surface-raised", "--color-bg-hover-raised"],
  ["band", "--color-bg-1"],
];

const SCREENS = [
  ["standard", []],
  ["HDR", [HDR_SCREEN]],
];

const MEASURED_MATERIAL = {
  dark: { overBlack: "#262626", overWhite: "#4e4e4e" },
  light: { overBlack: "#b4b4b4", overWhite: "#c8c8c8" },
};

const ACCENTS = ["orchid", "ember", "jade", "lagoon", "cobalt", "iris"];

const COLOURED_TEXT = [
  "--color-accent",
  "--color-accent-deep",
  "--color-ok",
  "--color-warn",
  "--color-warn-fg",
  "--color-err",
  "--color-info",
  "--color-step-llm-fg",
  "--color-step-structured-fg",
  "--color-step-route-fg",
  "--color-step-human-fg",
  "--color-step-wait-fg",
  "--color-step-stop-fg",
  "--color-step-finish-fg",
];

const html = (theme = "dark", attrs = {}) =>
  element({ tag: "html", classes: [theme], attrs, pseudos: [":root"] });

function token(el, name, conditions = []) {
  const value = resolveStyles(cascade, el, [name], { conditions })[name]?.value;
  assert.ok(value, `${name} is not declared for this element`);

  return value.replace(/var\((--[\w-]+)\)/g, (_, inner) => token(el, inner, conditions));
}

const tokens = (el, names, conditions) =>
  Object.fromEntries(names.map((name) => [name, token(el, name, conditions)]));

const toLinear = (channel) =>
  channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4;

const toGamma = (channel) =>
  channel <= 0.0031308 ? 12.92 * channel : 1.055 * channel ** (1 / 2.4) - 0.055;

function oklabLightness([red, green, blue]) {
  const [r, g, b] = [red, green, blue].map(toLinear);
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);

  return 0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s;
}

function oklchToSrgb(lightness, chroma, hue) {
  const a = chroma * Math.cos((hue * Math.PI) / 180);
  const b = chroma * Math.sin((hue * Math.PI) / 180);
  const l = (lightness + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const m = (lightness - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const s = (lightness - 0.0894841775 * a - 1.291485548 * b) ** 3;

  return [
    4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
    -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
    -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
  ].map(toGamma);
}

function parseColor(value) {
  const hex = value.match(/^#([0-9a-f]{6})$/i);
  if (hex) {
    const rgb = [0, 2, 4].map((offset) => parseInt(hex[1].slice(offset, offset + 2), 16) / 255);
    return { rgb, alpha: 1 };
  }

  const oklch = value.match(/^oklch\(([\d.]+) ([\d.]+) ([\d.]+)\)$/);
  if (oklch) return { rgb: oklchToSrgb(...oklch.slice(1).map(Number)), alpha: 1 };

  const rgba = value.match(/^rgba\((\d+), (\d+), (\d+), ([\d.]+)\)$/);
  if (rgba) {
    const [red, green, blue, alpha] = rgba.slice(1).map(Number);
    return { rgb: [red, green, blue].map((channel) => channel / 255), alpha };
  }

  const veil = value.match(/^color-mix\(in oklch, (.+) ([\d.]+)%, transparent\)$/);
  if (veil) return { rgb: parseColor(veil[1]).rgb, alpha: Number(veil[2]) / 100 };

  throw new Error(`Unsupported colour ${value}`);
}

function over(surface, value) {
  const base = parseColor(surface).rgb;
  const { rgb, alpha } = parseColor(value);

  return rgb.map((channel, index) => channel * alpha + base[index] * (1 - alpha));
}

const lightnessOver = (surface, value) => oklabLightness(over(surface, value));

function relativeLuminance(rgb) {
  const [r, g, b] = rgb.map(toLinear);

  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(foreground, background) {
  const [light, dark] = [relativeLuminance(foreground), relativeLuminance(background)].sort(
    (left, right) => right - left
  );

  return (light + 0.05) / (dark + 0.05);
}

const mix = (from, to, share) => from.map((channel, index) => channel * (1 - share) + to[index] * share);

const SURFACE_STEPS = [
  ["chrome → content", "--surface-chrome", "--surface-content"],
  ["content → raised", "--surface-content", "--surface-raised"],
  ["raised → selection", "--surface-raised", "--color-selection"],
  ["raised → raised selection", "--surface-raised", "--color-selection-raised"],
  ["content → line", "--surface-content", "--color-line"],
  ["chrome → row hover", "--surface-chrome", "--color-bg-hover"],
  ["content → row hover", "--surface-content", "--color-bg-hover"],
  ["raised → raised hover", "--surface-raised", "--color-bg-hover-raised"],
];

const PANE_STEPS = [
  ["content → band", "--surface-content", "--color-bg-1"],
  ["content → selection", "--surface-content", "--color-selection"],
];

const STEPS = { dark: SURFACE_STEPS, light: [...SURFACE_STEPS, ...PANE_STEPS] };

const MIN_STEPS = [
  ["dark", "standard", [], 0.05],
  ["light", "standard", [], 0.03],
  ["light", "HDR", [HDR_SCREEN], 0.02],
];

function stepSizes(theme, conditions) {
  const root = html(theme);
  const read = (name) => token(root, name, conditions);

  return STEPS[theme].map(([step, lower, upper]) => {
    const surface = read(lower);
    const delta = Math.abs(lightnessOver(surface, read(upper)) - lightnessOver(surface, surface));

    return [step, delta];
  });
}

test("every adjacent surface tier keeps its theme's minimum tonal step", () => {
  for (const [theme, screen, conditions, minimum] of MIN_STEPS) {
    for (const [step, delta] of stepSizes(theme, conditions)) {
      assert.ok(
        delta + ROUNDING >= minimum,
        `${theme} ${step} on a ${screen} screen steps ${delta.toFixed(3)} OKLCH L, below ${minimum}`
      );
    }
  }
});

test("an HDR screen keeps today's dark ramp", () => {
  assert.deepEqual(tokens(html(), Object.keys(HDR_RAMP), [HDR_SCREEN]), HDR_RAMP);
});

test("an HDR screen narrows every light step without inverting it", () => {
  const standard = stepSizes("light", []);
  const hdr = stepSizes("light", [HDR_SCREEN]);

  standard.forEach(([step, wide], index) => {
    const narrow = hdr[index][1];

    assert.ok(narrow > 0 && narrow <= wide + ROUNDING, `light ${step}: HDR ${narrow.toFixed(3)} vs standard ${wide.toFixed(3)}`);
  });
});

test("the HDR screen query overrides only the neutral ramp", () => {
  const hdrRules = cascade.rules.filter((rule) => rule.conditions.includes(HDR_SCREEN));
  assert.ok(hdrRules.length > 0);

  for (const rule of hdrRules) {
    for (const { prop } of rule.declarations) {
      assert.ok(RAMP.includes(prop), `${rule.selector} overrides ${prop}, outside the neutral ramp`);
    }
  }
});

test("text keeps AA contrast on every surface it sits on", () => {
  for (const theme of ["dark", "light"]) {
    for (const [screen, conditions] of SCREENS) {
      const root = html(theme);
      const read = (name) => token(root, name, conditions);

      for (const [backdrop, surface, veil] of TEXT_BACKDROPS) {
        const background = over(read(surface), read(veil ?? surface));

        for (const text of TEXT) {
          const ratio = contrast(parseColor(read(text)).rgb, background);

          assert.ok(
            ratio + ROUNDING >= MIN_TEXT_CONTRAST,
            `${theme} ${text} on ${backdrop} (${screen} screen) is ${ratio.toFixed(2)}:1`
          );
        }
      }
    }
  }
});

test("text tiers stay ordered from strongest to faintest", () => {
  for (const theme of ["dark", "light"]) {
    const root = html(theme);
    const surface = parseColor(token(root, "--surface-content")).rgb;
    const ratios = TEXT.map((text) => contrast(parseColor(token(root, text)).rgb, surface));

    for (let index = 1; index < ratios.length; index += 1) {
      assert.ok(ratios[index] < ratios[index - 1], `${theme} ${TEXT[index]} is not fainter than ${TEXT[index - 1]}`);
    }
  }
});

test("accent and status text keeps AA contrast on content and raised surfaces", () => {
  const gamuts = [[], [WIDE_GAMUT]];

  for (const theme of ["dark", "light"]) {
    for (const [screen, screenConditions] of SCREENS) {
      for (const gamut of gamuts) {
        for (const accent of ACCENTS) {
          const root = html(theme, { "data-accent": accent });
          const read = (name) => token(root, name, [...screenConditions, ...gamut]);

          for (const surface of ["--surface-content", "--surface-raised"]) {
            const background = parseColor(read(surface)).rgb;

            for (const text of COLOURED_TEXT) {
              const ratio = contrast(parseColor(read(text)).rgb, background);

              assert.ok(
                ratio + ROUNDING >= MIN_TEXT_CONTRAST,
                `${theme} ${accent} ${text} on ${surface} (${screen}${gamut.length ? ", p3" : ""}) is ${ratio.toFixed(2)}:1`
              );
            }
          }
        }
      }
    }
  }
});

test("primary actions keep AA contrast at rest and on hover", () => {
  for (const theme of ["dark", "light"]) {
    for (const accent of ACCENTS) {
      for (const gamut of [[], [WIDE_GAMUT]]) {
        const root = html(theme, { "data-accent": accent });
        const read = (name) => parseColor(token(root, name, gamut)).rgb;

        for (const fill of ["--color-primary", "--color-primary-hover"]) {
          const ratio = contrast(read("--color-on-primary"), read(fill));

          assert.ok(ratio + ROUNDING >= MIN_TEXT_CONTRAST, `${theme} ${accent} on-primary on ${fill} is ${ratio.toFixed(2)}:1`);
        }
      }
    }
  }
});

test("text on the window glass keeps AA contrast over any desktop brightness", () => {
  hegel.test((tc) => {
    const theme = tc.draw(gs.sampledFrom(["dark", "light"]));
    const [screen, conditions] = tc.draw(gs.sampledFrom(SCREENS));
    const brightness = tc.draw(gs.floats({ minValue: 0, maxValue: 1 }));
    const text = tc.draw(gs.sampledFrom(TEXT));

    const root = html(theme, { "data-window-glass": "" });
    const read = (name) => token(root, name, conditions);
    const { overBlack, overWhite } = MEASURED_MATERIAL[theme];
    const material = mix(parseColor(overBlack).rgb, parseColor(overWhite).rgb, brightness);

    const transparency = parseFloat(read("--window-transparency")) / 100;
    const glass = mix(parseColor(read("--surface-chrome")).rgb, material, transparency);
    const shownText = mix(glass, parseColor(read(text)).rgb, Number(read("--pane-rest-opacity")));
    const ratio = contrast(shownText, glass);

    assert.ok(
      ratio + ROUNDING >= MIN_TEXT_CONTRAST,
      `${theme} ${text} over a ${brightness} desktop (${screen}) is ${ratio.toFixed(2)}:1`
    );
  });
});
