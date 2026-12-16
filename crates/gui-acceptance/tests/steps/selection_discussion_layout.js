// Executed by WebDriver in the Docker webview; returns measured evidence.
const [theme, width, expectedPending] = arguments;
const isLightTheme = document.documentElement.classList.contains("light");
const themeApplied = isLightTheme === (theme === "light");

const thread = document.querySelector('[data-testid="selection-mini-thread"]');

thread.style.width = `${width}px`;
thread.style.maxWidth = "none";
thread.scrollIntoView({
  block: "end",
  inline: "center",
  behavior: "instant",
});

const threadStyle = getComputedStyle(thread);
const threadBackground = threadStyle.backgroundColor;
const messages = thread.querySelector(".selection-mini-messages");

const bounds = messages.getBoundingClientRect();
const messageAreaRight = bounds.left + messages.clientWidth;

const components = (color) => {
  const body = color.slice(color.indexOf("(") + 1, color.lastIndexOf(")"));
  const opaque = body.split("/")[0].replaceAll(",", " ").trim();
  const tokens = opaque.split(/\s+/).filter((token) => token !== "srgb");

  return tokens.slice(0, 3).map((token) => Number.parseFloat(token) || 0);
};

const decodeSrgb = (value) =>
  value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;

const oklabToLinearSrgb = ([lightness, a, b]) => {
  const l = (lightness + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const m = (lightness - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const s = (lightness - 0.0894841775 * a - 1.291485548 * b) ** 3;

  return [
    4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
    -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
    -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
  ].map((value) => Math.min(1, Math.max(0, value)));
};

const linearSrgb = (color) => {
  const values = components(color);

  if (color.startsWith("oklch")) {
    const [lightness, chroma, hue] = values;
    const radians = (hue * Math.PI) / 180;

    return oklabToLinearSrgb([
      lightness,
      chroma * Math.cos(radians),
      chroma * Math.sin(radians),
    ]);
  }

  if (color.startsWith("oklab")) return oklabToLinearSrgb(values);
  if (color.startsWith("color(")) return values.map(decodeSrgb);

  return values.map((value) => decodeSrgb(value / 255));
};

const luminance = (color) => {
  const linearChannels = linearSrgb(color);

  return linearChannels.reduce(
    (sum, value, index) => sum + value * [0.2126, 0.7152, 0.0722][index],
    0,
  );
};

const contrast = (foreground, background) => {
  const foregroundLuminance = luminance(foreground);
  const backgroundLuminance = luminance(background);
  const lighter = Math.max(foregroundLuminance, backgroundLuminance);
  const darker = Math.min(foregroundLuminance, backgroundLuminance);

  return (lighter + 0.05) / (darker + 0.05);
};

const paintedBackground = (element) => {
  for (let node = element; node; node = node.parentElement) {
    const color = getComputedStyle(node).backgroundColor;
    const alpha = color.match(/[\d.]+/g)?.[3];
    if (color !== "transparent" && alpha !== "0") return color;
  }

  return threadBackground;
};

// Rows come from the main chat's Thread renderer; they must stay legible and
// inside the inline card at every width.
const userMessages = [...messages.querySelectorAll(".evrow--user")];
const bubbles = userMessages.map((message) => {
  const text = message.querySelector(".ev-text");
  const style = getComputedStyle(text);
  const textContrast = contrast(style.color, threadBackground);

  return {
    inside: message.getBoundingClientRect().right <= messageAreaRight + 1,
    wraps: text.scrollWidth <= text.clientWidth + 1,
    contrast: textContrast,
    background: style.color,
  };
});

const assistantMessages = [...messages.querySelectorAll(".evrow--agent")];
const assistants = assistantMessages.map((message) => {
  const rect = message.getBoundingClientRect();
  const inside =
    rect.left >= bounds.left - 1 && rect.right <= messageAreaRight + 1;
  const markdown = message.querySelector("strong, ul");

  return inside && !!markdown;
});

const alert = thread.querySelector('[role="alert"]');
let errorContrast = true;

if (alert) {
  const alertStyle = getComputedStyle(alert);
  const textContrast = contrast(alertStyle.color, threadBackground);

  errorContrast = textContrast >= 4.5;
}

const indicatorLabel = thread.querySelector(
  '[data-testid="thinking-indicator"] .text-sm',
);
// The shader thinking line draws its phrase in a canvas, in its own mono
// face; only its no-WebGL2 text fallback has to match the thread typography.
const indicatorCanvas = thread.querySelector(
  '[data-testid="thinking-indicator"] canvas[data-testid="thinking-line"]',
);
let indicatorContrast = true;
let indicatorTypography = !expectedPending || !!indicatorCanvas;

if (indicatorLabel) {
  const labelStyle = getComputedStyle(indicatorLabel);
  const backgroundStyle = getComputedStyle(indicatorLabel.parentElement);
  const textContrast = contrast(
    labelStyle.color,
    backgroundStyle.backgroundColor,
  );

  indicatorContrast = textContrast >= 4.5;

  const typographyProperties = [
    "fontFamily",
    "fontSize",
    "fontWeight",
    "fontStyle",
    "lineHeight",
    "letterSpacing",
  ];

  indicatorTypography = typographyProperties.every(
    (property) => labelStyle[property] === threadStyle[property],
  );
}

const labels = [
  ...thread.querySelectorAll(".selection-mini-speaker, .selection-mini-badge"),
];
const labelContrast = labels.every((node) => {
  const style = getComputedStyle(node);
  const textContrast = contrast(style.color, threadBackground);

  return textContrast >= 4.5;
});

const composer = thread.querySelector("textarea");
const placeholderStyle = getComputedStyle(composer, "::placeholder");
const placeholderTextContrast = contrast(
  placeholderStyle.color,
  paintedBackground(composer),
);
const placeholderContrast = placeholderTextContrast >= 4.5;

const indicator = thread.querySelector('[data-testid="thinking-indicator"]');
const pending = !!indicator;
let indicatorVisible = true;

if (indicator) {
  const rect = indicator.getBoundingClientRect();

  indicatorVisible =
    rect.height > 0 && rect.top >= 0 && rect.bottom <= innerHeight;

  for (
    let parent = indicator.parentElement;
    parent && parent !== document.body;
    parent = parent.parentElement
  ) {
    const parentStyle = getComputedStyle(parent);
    const clipsContent = /(auto|hidden|scroll|clip)/.test(
      parentStyle.overflowY,
    );

    if (clipsContent) {
      const clip = parent.getBoundingClientRect();

      indicatorVisible &&= rect.top >= clip.top && rect.bottom <= clip.bottom;
    }
  }
}

const noOverflow =
  thread.scrollWidth <= thread.clientWidth + 1 &&
  messages.scrollWidth <= messages.clientWidth + 1;
const pendingMatches =
  expectedPending === undefined || pending === expectedPending;
const bubblesPass = bubbles.every(
  (bubble) => bubble.inside && bubble.wraps && bubble.contrast >= 4.5,
);
const assistantsPass = assistants.every(Boolean);
const hasModelLabels = /Next reply:|Reply:/.test(thread.textContent);

const pass =
  themeApplied &&
  pendingMatches &&
  bubbles.length > 0 &&
  bubblesPass &&
  assistantsPass &&
  noOverflow &&
  messages.scrollHeight <= messages.clientHeight + 1 &&
  labelContrast &&
  placeholderContrast &&
  errorContrast &&
  indicatorContrast &&
  indicatorTypography &&
  indicatorVisible &&
  !hasModelLabels;

return {
  pass,
  pending,
  themeApplied,
  historyHeight: messages.clientHeight,
  historyScrollable: messages.scrollHeight > messages.clientHeight + 1,
  background: bubbles[0]?.background,
  bubbles,
  assistants,
  noOverflow,
  labelContrast,
  placeholderContrast,
  errorContrast,
  indicatorContrast,
  indicatorTypography,
  indicatorVisible,
};
