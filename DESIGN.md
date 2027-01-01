---
version: beta
name: Hearth (Vertebrae GUI)
description: Vertebrae's desktop GUI design system. Charcoal surfaces with a rose-quartz accent (mulberry on cream in light), Geist for interface text, JetBrains Mono for data, and Newsreader reserved for brand and display moments. Glow is reserved as a semantic signal for live execution state.
colors:
  bg: "#0b0b0b"
  bg-1: "#171717"
  bg-2: "#232323"
  bg-3: "#2f2f2f"
  bg-4: "#3c3c3c"
  fg: "#f4f1ec"
  fg-soft: "#cccac6"
  fg-mute: "#b3b1ad"
  fg-faint: "#a8a6a2"
  line: "#2f2f2f"
  line-strong: "#3c3c3c"
  accent: "#dda7c7"
  accent-deep: "#eac1d9"
  accent-wash: "#2d2029"
  on-primary: "#0a0a0a"
  bg-light: "#faf6ec"
  bg-1-light: "#f2ede0"
  fg-light: "#1a1a20"
  fg-mute-light: "#54534b"
  line-light: "#dcd4c1"
  accent-light: "#854568"
typography:
  family-sans: "Geist"
  family-mono: "JetBrains Mono"
  family-serif: "Newsreader"
  size-content: "14px"
  size-secondary: "13px"
  size-meta: "12px"
rounded:
  mark: "2px"
  inner: "3px"
  md: "5px"
  lg: "8px"
  xl: "12px"
  full: "9999px"
---

# Hearth, the Vertebrae GUI design system

Tokens live in `crates/gui/src/index.css` (`@theme` primitives plus the `:root`
adapter vocabulary `--bg`, `--fg`, `--s-*`, `--r-*`). This document describes
the rules for using them; when a value here and `index.css` disagree,
`index.css` wins and this file should be corrected.

Hearth is a quiet chrome: tonal surface steps, hairlines, one accent, and
generous spacing. Static UI is flat. The rule that keeps execution state
legible:

> **Glow means running. Nothing else.**

Hover, selection, focus, and emphasis are conveyed through tonal shifts and
the accent. A glow appears only on entities that are actively executing — an
in-progress step pill, a live timeline node, a streaming speaker ember, an
animated edge for a transition currently flowing.

## Colors

### Dark theme (default)

| Token | Value | Role |
| --- | --- | --- |
| `--color-bg` | `#0b0b0b` | App background |
| `--color-bg-1` | `#171717` | Panels, panes |
| `--color-bg-2` | `#232323` | Raised surfaces, popovers, composer |
| `--color-bg-3` / `bg-4` | `#2f2f2f` / `#3c3c3c` | Hover, selected rows, chips |
| `--color-line` / `line-strong` | `bg-3` / `bg-4` | Hairlines, emphasized dividers |
| `--color-fg` | `#f4f1ec` | Body, headings |
| `--color-fg-soft` | `#cccac6` | Secondary copy, controls at rest |
| `--color-fg-mute` | `#b3b1ad` | Labels, timestamps, icons at rest |
| `--color-fg-faint` | `#a8a6a2` | Hints, help text, completed-activity dots |
| `--color-fg-ghost` | `#2a2a2a` | Decorative separators and arrows only, never words |
| `--color-accent` | `#dda7c7` | Primary action, selection indicator, focus |
| `--color-accent-wash` | `#2d2029` | Selected nav item, accent badges |

Every text token (`fg` through `fg-faint`) keeps WCAG AA 4.5:1 on chrome,
content, raised, selection, raised selection, the band and both hover washes,
in both themes and on both display ramps; `scripts/display-ramp.test.mjs`
checks every pairing and that the tiers stay ordered. Accent, status and
step `-fg` text keeps 4.5:1 on content and raised for every accent, on both
ramps and with the P3 chroma lift, and `--color-on-primary` keeps 4.5:1 on the
primary action at rest and on hover. Text tokens do not change between display
ramps.

Surface values are the Standard display ramp (see below).

### Display variants: Standard and HDR

The neutral ramp has two variants. There is no setting: CSS picks the variant
from the screen the window is on, with `@media (dynamic-range: high)` in
`tokens.css`.

| Variant | When | Dark ramp `bg` → `bg-4` (OKLCH L) | Row hover / raised hover |
| --- | --- | --- | --- |
| Standard | Screens without HDR headroom (the base values) | 0.150 · 0.205 · 0.255 · 0.305 · 0.355 | 6% / 10% fg |
| HDR | Screens matching `(dynamic-range: high)` | `#0a0a0a` · `#111111` · `#161616` · `#1f1f1f` · `#2a2a2a` | 4% / 8% fg |

| Variant | When | Light ramp `bg` → `bg-4` (OKLCH L) | Row hover / raised hover |
| --- | --- | --- | --- |
| Standard | The base values | 0.966 · 0.935 · 0.900 · 0.865 · 0.800 | 5% ink / 8% fg |
| HDR | Screens matching `(dynamic-range: high)` | 0.978 · 0.954 · 0.928 · 0.890 · 0.830 | 3.5% ink / 6% fg |

Every adjacent tier (chrome → content → raised → selection, raised → raised
selection, row and raised hovers, content → `--color-line`, and in light
content → band and content → selection) keeps a minimum OKLCH L step so the
sheet, cards, bands and selected rows read; `scripts/display-ramp.test.mjs`
enforces it. The minimums are dark Standard 0.05, light Standard 0.03 and
light HDR 0.02. Light steps are smaller because the eye resolves lightness
differences near paper white more finely than near black; the HDR light ramp
narrows every step without inverting any. Dark HDR keeps its finer steps
unchecked, because they are tuned for an XDR panel. The variant switches live when the window moves to
a screen with a different dynamic range. A variant overrides only `bg`…`bg-4` and
the two hover washes; selection, lines, disabled and user-message fills derive
from the ramp, and accents, status hues and the `color-gamut: p3` chroma lift
are shared by both.

`dynamic-range: high` means the screen has EDR headroom: macOS reports
external monitors running in HDR mode as high, so they get the HDR ramp.

### Light theme

`.light` on `<html>` swaps to warm paper: a low-chroma neutral ramp at hue 85
with warm-brown ink, a near-white raised surface for floats, and a mulberry
accent. Values are the Standard ramp; HDR overrides only the ramp and hovers
(see Display variants).

| Token | Standard | HDR | Role |
| --- | --- | --- | --- |
| `--color-bg` | `oklch(0.966 0.009 85)` `#f6f3ed` | `oklch(0.978 0.008 85)` `#faf7f2` | Content sheet (paper) |
| `--color-bg-1` | `oklch(0.935 0.011 85)` `#ede9e1` | `oklch(0.954 0.01 85)` `#f3efe8` | Chrome, bands (review bar, checks drawer, file panels) |
| `--color-bg-2` | `oklch(0.9 0.012 85)` `#e2ded5` | `oklch(0.928 0.011 85)` `#eae7df` | Selection, raised selection, user message, disabled fill, `line-soft` |
| `--color-bg-3` | `oklch(0.865 0.013 85)` `#d6d2c9` | `oklch(0.89 0.012 85)` `#dedad2` | `--color-line` |
| `--color-bg-4` | `oklch(0.8 0.015 85)` `#c2bdb3` | `oklch(0.83 0.014 85)` `#cbc7bd` | `line-strong`, disabled border |
| `--color-bg-hover` | `rgba(40, 32, 20, 0.05)` | `rgba(40, 32, 20, 0.035)` | Row hover |
| `--color-bg-hover-raised` | 8% fg | 6% fg | Raised-control hover |
| `--surface-raised` | `oklch(0.998 0.003 85)` `#fffefc` | same | Menus, popovers, palette, composer, comment cards |
| `--color-fg` | `oklch(0.22 0.012 75)` `#1e1a14` | same | Body, headings |
| `--color-fg-soft` | `oklch(0.34 0.012 75)` `#3c3731` | same | Secondary copy |
| `--color-fg-mute` | `oklch(0.425 0.012 75)` `#524e47` | same | Labels, timestamps |
| `--color-fg-faint` | `oklch(0.47 0.012 75)` `#5f5a54` | same | Hints, help text |
| `--color-fg-ghost` | `oklch(0.77 0.015 80)` `#b9b3aa` | same | Decorative only, never words |
| `--color-accent` | `oklch(0.48 0.11 345)` | same | Mulberry; per-accent values in `tokens.css` |
| `--color-on-primary` | `oklch(0.985 0.006 85)` | same | Text on the primary action |
| `--color-ok` / `warn` / `err` / `info` | `oklch(0.5 0.15 145)` / `oklch(0.55 0.119 70)` / `oklch(0.5 0.18 25)` / `oklch(0.48 0.087 220)` | same | Status; `-fg` variants for text |

Floats use `--shadow-1..3` in a warm brown `--shadow-ink` with a white
`--edge-lit` top edge. Status and step colours are re-tuned per theme for
contrast, and the P3 block lifts their chroma.

### Status and step kinds

`--color-ok`, `--color-warn`, `--color-err`, `--color-info` (each with a
`-wash` variant) are semantic only. Step types keep their own hues
(`--color-step-*`, with `-wash` and `-fg` variants); this is the sanctioned
exception to the one-accent rule, used as icon/lamp tints, never as fills for
whole surfaces.

Theme is toggled by adding `light` or `dark` to `<html>` (see
`hooks/useTheme.ts`). The default is dark.

## Typography

| Role | Family | Use |
| --- | --- | --- |
| Interface | Geist 400/500/600 | All chrome: pane and panel titles, buttons, menus, labels, body copy |
| Data | JetBrains Mono 400/500 | IDs, timestamps, token/context counts, model IDs, paths, code, step-type values |
| Display | Newsreader | Brand wordmark and project monogram, empty-state marks, Hearth "cursive roles" (accent numerals, ledes, field hints, inline `<em>`) |


### Type scale

One scale on a 14px content base. Every font size uses one of its tokens, defined
in `crates/gui/src/styles/tokens.css`; text of equal importance uses the same
token on every surface.

| Token | Default | Use |
| --- | --- | --- |
| `--text-content` (`text-content`) | 14px | Chat prose, user turns, the composer, file names, table cells, task titles, body copy |
| `--text-code` (`text-code`) | = secondary | Code blocks, Pierre diffs (`--diffs-font-size`), `CodeSnippet`, `PierrePanelCode`, call trees |
| `--text-secondary` (`text-secondary`) | 13px | Supporting text, controls, labels, descriptions, inline code within content |
| `--text-meta` (`text-meta`) | 12px | Timestamps, counts, IDs, badges, key hints, eyebrows; the smallest text size |
| `--text-lg` … `--text-5xl`, `--text-lede`, `--text-hero`, `--text-display` | 16–56px, clamp | Headings, ledes and display moments |

- **One scaling mechanism.** Settings → Appearance → Text size (75–150%) sets
  `--text-scale`, and the root font size is `16px × --text-scale`. All tokens
  are rem, so every surface scales together. There is no density mode, no
  per-surface reading scale and no screen- or width-dependent root size.
- **No literal font sizes.** Stylelint's `vertebrae/no-font-size-literals`
  rejects px/rem font sizes (including the `font` shorthand and
  `--*font-size` properties) outside `tokens.css`;
  `scripts/check-font-size-classes.mjs` rejects `text-[Npx]` classes, retired
  Tailwind sizes (`text-xs`, `text-sm`, `text-base`, …) and literal inline
  `fontSize` values. Both run in `npm run lint:css`. Relative sizes (`em`, `%`)
  are allowed for fixed relationships to the surrounding text.
- **Exception: SVG user units.** SVG text laid out in diagram user units keeps
  numeric sizes because the diagram's zoom scales it: the statechart viewer
  (`Artifacts/StatechartViewer.tsx`) and machine-diagram parts
  (`MachineDiagram/SvgText.tsx`, `MIN_TEXT_SIZE`).
- **Mono is for data, not labels.** Speaker labels, section headings, table
  headers, breadcrumbs, step types, workflow state and menu items are
  sentence-case sans. Mono is reserved for IDs, timestamps, counts and paths.
- **No uppercase labels.** Write labels in sentence case in the source. Stylelint
  rejects `text-transform: uppercase` and `check-font-size-classes.mjs` rejects
  `uppercase` classes; `first-letter:uppercase` stays allowed for sentence-casing
  dynamic values.
- **Serif is never chrome.** Pane titles, panel/modal titles and breadcrumbs
  are sans.

## Hierarchy and elevation

Hierarchy is composed from:

1. **1px borders** in `border` or `border-strong`.
2. **Tonal background shifts** — `bg-primary` → `bg-secondary` → `bg-tertiary` (~6 lightness steps each).
3. **The SpineRule divider** between major sections (see Components).

**No box-shadow for in-flow elevation.** Cards, buttons, inputs and rows do not use shadow to suggest depth. The only allowed shadows are:

- The semantic glow utilities scoped to running-state (see below).
- The shared focus halo (see Focus below).
- The float layer: surfaces that sit above the page (`.hc-panel`, popovers,
  the ⌘K palette, the transcript comment card) use `--shadow-1..3` plus the
  `--edge-lit` 1px top edge. In light mode the shadows use `--shadow-ink`, a
  warm brown ink, never a cool near-black. SVG shapes that `box-shadow` cannot
  lift use `--drop-1`, the same shadow as a `drop-shadow()` filter.
- The selected-row accent bar (see Selection below).

### Surface tiers

The window has two depth levels plus overlays. Use the tier tokens rather than
raw backgrounds; they resolve through the Standard or HDR ramp (see Colors), so
components never branch on the display variant:

| Tier | Use | Dark | Light |
| --- | --- | --- | --- |
| `--surface-chrome` | Title bar, icon rail and sidebar | `bg` | `bg-1` |
| `--surface-content` | The content sheet and every pane inside it (lists, detail, chat, Atlas) | `bg-1` | `bg` (paper) |
| `--surface-raised` | Cards, selected nav items, menus, popovers and the composer | `bg-2` | near-white `oklch(0.998 0.003 85)` |

The content sheet is lifted above the chrome by tone and a 1px `--line` edge.
Panes inside it share `--surface-content` and are split by 1px lines, never by
a different tint, a gap or a shadow. `bg-2`/`bg-3` are for raised elements
only.

### Window glass

On macOS the window is glass: `.app-window` paints a tinted
`--window-surface` over the native blur of the desktop. The title bar, the rail
and every resting panel are clear and show it. Only the title bar and the rail
add the frosted `--rail-grain`; panels stay smooth. The panel that has the keyboard
is solid (`--pane-active-surface`), so it is the only opaque surface in the
frame. Resting content stays at `--pane-rest-opacity` (90%).

- Tune the glass with `--window-transparency` and `--rail-grain`. Run
  `bun run test:cascade` afterwards: it checks text contrast over any desktop.
- Panel edges use `--panel-edge` and `--panel-rim`: a translucent hairline that
  takes on the colour behind it, with a thin dark line outside. Do not put an
  opaque `--line` around a glass panel.
- A resting panel over other content blurs it (`--pane-backdrop`) until it
  cannot be read. Sticky bars inside a panel use the same token.
- The expanded chat and its list are one frame split by a hairline. While another
  pane of the chat has the keyboard, the list sits on `--history-rest-surface`,
  about 80% opaque. When another panel has it, the list and the chat are equally
  clear.
- A panel fades between solid and clear with `--pane-fade` (`--t-slow`), in step
  with its text. Only the panel paints `--surface-content`; a fill repeated
  inside it would cut the fade short. Anything that sets its own `transition` on
  a panel must list `--pane-fade` too. Reduce Motion switches it off.
- Increase Contrast, Reduce Transparency, forced colours and other platforms get
  the opaque tiers above. `useWindowGlass` decides.

### Hover and selection

- `--color-bg-hover` is the hover for list rows on chrome or content surfaces.
  It is a plain `rgba`, because `color-mix` hover backgrounds flash in
  WKWebView.
- `--color-bg-hover-raised` is the stronger hover (10% fg on Standard, 8% on HDR) for raised
  controls: cards, chips, composer controls, header icon buttons and tabs.
- A selected row uses the shared treatment: `--color-selection` background
  plus `box-shadow: inset 3px 0 0 var(--color-accent)` on the leading edge.
  Keep the hover state identical to the selected state so selection does not
  flicker under the pointer.
- An active item inside a raised surface (menu, palette, composer history)
  uses `--color-selection-raised`: `bg-4` in dark, `bg-2` in light.

### Focus

Focus styling goes through the shared halo block in `index.css`: mark the
element with `data-focus-halo` (`within` for composite fields such as the
composer, `surface` for floating surfaces, `overlay` for full-bleed viewers,
`none` to opt out). Don't add per-component focus rings.

### The glow rule

A glow is permitted **only when an entity is actively executing**. This includes:

- Status pills with `step_name === "in_progress"` (currently using `animate-pulse-glow`).
- Active-now timeline nodes in `ExecutionHistory` and the workflow pipeline.
- Animated React Flow edges representing in-flight workflow transitions (`signal-flow`).
- Indicator dots for daemons or runners in their live state.
- The active-route bar in the sidebar (live "where am I" cue).

Glow is **not** permitted for:

- Hover (use `bg-bg-hover` or `border-border-strong`).
- Selection (use `ring-1 ring-primary` outline or accent left-border).
- Focus on inputs (use `border-primary`).
- Emphasis on cards or panels.
- Decoration of any kind.

The CSS variables `--shadow-glow`, `--shadow-glow-sm`, and the keyframes `pulse-glow` / `signal-flow` exist for these running-state cases and should not be applied elsewhere.

## Shapes

| Token | Value | Use |
| --- | --- | --- |
| `radius-mark` | `2px` | Swatches, step strips, checkboxes |
| `radius-inner` | `3px` | Segments inside a control, derived from `radius-md` |
| `radius-md` | `5px` | Buttons, icon buttons, inputs, rows, menu items, badges, ID chips, inline code |
| `radius-lg` | `8px` | Cards, panels, popovers, composer |
| `radius-xl` | `12px` | Command palette, large overlays |
| `radius-full` | `9999px` | Status pills, indicator dots |

Avoid sizes outside this scale. `cornerRadius.test.ts` rejects literal radii in stylesheets and components.

## Components

### `<SpineRule />`

A horizontal divider rendered as a row of short equal-length segments separated by gaps (default: 7 segments, 24px each, 6px gap, 1px tall, in `border` tone). Used between major sections instead of a continuous `<hr>` or a heavy `border-b`.

```tsx
<SpineRule />            // default 7 segments
<SpineRule segments={5} />
```

It is what gives the panel structural rhythm without drawing an unbroken line. Use it between major zones (e.g. between `ACCEPTANCE CRITERIA` and `PROGRESS` in the task detail panel). Continuous 1px borders read as "every section is the same weight" — SpineRule says "this is the next zone."

### Buttons

A button group has at most **one** accent-filled button — the primary action. All others demote to outline or ghost.

```text
[ Run Step ]   [ ⚡ Run Workflow ]   [ Chat ]   [ Delete ]
   outline           solid accent     ghost     ghost (red on hover)
```

For the task detail panel:

- **Run Workflow** is the primary action (the whole point is to move the task through the workflow). Solid accent background, `on-primary` text.
- **Run Step** is secondary (running just one step is a manual override). Neutral outline using `border-border-strong`.
- **Chat** is tertiary. Ghost button — no border, `text-text-secondary`, hover lifts to `text-text-primary` with `bg-bg-hover`.
- **Delete** is destructive. Ghost neutral by default — turns `error` red only on hover. Never destructive-colored at rest.

### Inputs

Input sits on `bg-tertiary` with a 1px `border`. Focus uses the shared halo (see Focus); no glow and no extra shadow. Placeholder text is `text-muted`.

### Cards and surfaces

`.card` uses `bg-secondary`, 1px `border`, `radius-lg`, generous padding. Hover lifts the border to `border-strong`. No shadow, no accent border on hover.

### Status pills (steps and validation)

Step pills (`backlog`, `todo`, `in_progress`, `pending_review`, `done`, `rejected`) and validation pills (`human`, `machine`) use the corresponding status color at 10% opacity background + full status color text:

```text
.bg-warning/10 .text-warning   // in_progress, human
.bg-success/10 .text-success   // done, met
.bg-info/10    .text-info      // pending_review, machine
.bg-error/10   .text-error     // rejected, not_met
.bg-bg-tertiary .text-text-muted // backlog, pending
```

The `in_progress` pill additionally gets `animate-pulse-glow` because the entity is *running*. No other status pill glows.

### Acceptance criteria checkbox

Three states:

- **Pending**: hollow circle, 1px `border-border-strong`, no fill.
- **Met**: filled `bg-success/20` with checkmark in `success`.
- **Not met**: filled `bg-error/20` with X in `error`.

### Workflow zone (pipeline view)

Workflows in the pipeline view use a dashed border (`2px dashed`) in `rgba(100, 116, 139, 0.4)` by default. When highlighted via a transition click, the dashed border switches to the accent. **No solid ring is added** — the dashed accent border alone communicates the highlight. Selected workflows (clicked directly) keep a solid `ring-2 ring-primary` to distinguish active selection from transition-highlight.

## Chrome reduction patterns

These keep surfaces minimal while every capability stays reachable.

- **Overflow menu.** Pane headers show at most title, context chip, status
  dot, one or two contextual toggles (shown inline only while open or busy),
  Stop, `⋯`, and close. Everything else lives in the `⋯` menu
  (`molecules/OverflowMenu`), which closes on selection, outside click and
  Escape, and returns focus to its trigger.
- **Model chip.** The composer shows a permission chip and a single model chip
  (`provider · model · effort`). Provider, model, effort and speed pickers live
  in the chip's popover. A stale or unsupported choice marks the chip with
  `warn` instead of adding inline controls.
- **Quiet activity rows.** Completed background work and notices render as a
  single muted sans line with a flat dot. Only warnings get a boxed wash; only
  live rows (thinking, subagent progress) get the accent ember.
- **⌘K palette.** One keyboard entry point for pages, tasks, chats and app
  actions, with scope tabs and a key-hint footer.

## Layout and spacing

Spacing follows Tailwind's 4px base unit. Common values used here:

- `1` (0.25rem), `2` (0.5rem), `3` (0.75rem), `4` (1rem), `6` (1.5rem), `8` (2rem), `12` (3rem).

For the task detail panel:

- Inter-section gap: rendered as `py-3 px-4` around the `SpineRule`, giving ~36px of breathing between major zones.
- Within sections (e.g. `SpecSection`), label-to-content gap is `space-y-2` (8px) and group-to-group gap is `space-y-5` (20px) so each label/content pair reads as a cohesive unit.
- Inside `CollapsibleSection`, the body content has `pb-6` so the section feels closed off before the SpineRule.

## Motion

Transitions use `--t-fast` (100ms), `--t-base` (180ms) or `--t-slow` (280ms) with `--ease`. Hover states are tonal background or text color shifts only. Size transitions must switch off while the user drives the size directly (panel drag, window resize), or the surface trails the pointer; `.hc-panel[data-resizing]` does this for the chat panel.

Functional motion is permitted:

- `animate-pulse-glow` on running entities.
- `animate-signal-flow` on dashed React Flow edges representing live transitions.
- `animate-flash-border` for assignment / arrival highlights (one-shot, ~2s).
- `animate-fade-in-up` for list mounts.

Decorative motion is not permitted: no scale-on-hover, bounce, spring, glow-on-hover, particle effects, gradients, aurora, or animated decorative shapes.

## Don'ts

- Don't add glow except for live-execution semantics — see the glow rule above.
- Don't introduce a fourth type family, and don't use Newsreader for chrome (titles, labels, menus).
- Don't use Geist for IDs / timestamps / numerics, or JetBrains Mono for labels and body copy.
- Don't add shadow-based elevation to in-flow cards, buttons, or inputs; shadows belong to the float layer.
- Don't add hover glow, glow-border, or shadow-glow to anything that is not actively running.
- Don't use the dot-grid background (`.neural-grid` is intentionally a no-op now — references are kept only to avoid touching every page; do not add new ones).
- Don't lighten or desaturate `accent` between themes — the hex is identical in both.
- Don't add a third accent color. The palette ships one. Status colors are semantic, not decorative.
- Don't use pure white or pure black for text or backgrounds. Use the warm neutrals defined above.
- Don't put more than one accent-filled element per visual cluster (button row, header, badge group). Demote the rest to outline or ghost.

## Implementation notes

- Tokens live in `crates/gui/src/index.css` under `@theme { ... }`. Tailwind v4 auto-generates utility classes from the `--color-*` variables — so `bg-primary`, `text-text-primary`, `border-border-strong` etc. are all available without extra config.
- `--color-primary` aliases `--color-accent`. Prefer `primary` for filled actions and `accent` for indicators.
- The `SpineRule` component lives at `crates/gui/src/components/SpineRule.tsx`.
- The light theme is selected by adding the `light` class to `<html>`. See `hooks/useTheme.ts`.
