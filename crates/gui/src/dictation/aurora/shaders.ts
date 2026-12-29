import { THINKING_LINE_VERTEX_SHADER, type SceneProgram } from "../../components/ThinkingLine";
import { AFTERGLOW, TRAVEL } from "./flights";
import { BANDS, HISTORY } from "./landscape";

const float = (value: number) => value.toFixed(4);

const COLORS = `
/** Foot, body and crest of the landscape, and loose grains. */
uniform vec3 u_colors[4];
uniform float u_glow;
uniform float u_light;
`;

/**
 * The dots. `u_columns` has the height and trail of each column, and
 * `u_history` the light and highlight of each band over the last two seconds.
 * A strong band has large, bright dots. Older sound lies deeper in its hill, and
 * dims in the trail that a falling hill leaves.
 */
const LANDSCAPE = `#version 300 es
precision highp float;
uniform vec2 u_size;
uniform float u_dpr;
uniform float u_time;
uniform float u_seed;
uniform float u_cell;
uniform float u_ground;
uniform float u_inset;
uniform float u_row;
uniform sampler2D u_columns;
uniform sampler2D u_history;
${COLORS}
out vec4 color;

float hash(vec2 p) {
  vec3 q = fract(vec3(p.xyx) * 0.1031);
  q += dot(q, q.yzx + 33.33);
  return fract((q.x + q.y) * q.z);
}

/** Light and highlight of the band at a place, some seconds ago. */
vec2 past(float across, float age) {
  float band = clamp((across - 0.12) / 0.76, 0.0, 1.0) * ${float(BANDS - 1)} + 0.5;
  float row = u_row + 0.5 - min(age * 30.0, ${float(HISTORY - 2)});
  return texture(u_history, vec2(band / ${float(BANDS)}, row / ${float(HISTORY)})).rg;
}

vec3 ramp(float height) {
  return height < 0.5
    ? mix(u_colors[0], u_colors[1], height * 2.0)
    : mix(u_colors[1], u_colors[2], height * 2.0 - 1.0);
}

void main() {
  vec2 px = gl_FragCoord.xy / u_dpr;
  if (px.y > u_ground + 30.0) discard;
  vec2 cell = floor(px / u_cell);
  vec2 center = (cell + 0.5) * u_cell;
  float across = (center.x - u_inset) / (u_size.x - 2.0 * u_inset);
  if (across <= 0.0 || across >= 1.0) discard;

  vec2 heights = texture(u_columns, vec2(across, 0.5)).rg * u_ground;
  float below = heights.x - center.y;
  float height = center.y / u_ground;
  float chance = hash(cell + u_seed);
  float beat = hash(cell + u_seed + floor(u_time * 5.0 + chance * 9.0) * 17.0);
  vec3 tint = ramp(clamp(mix(height, center.y / max(heights.x, 30.0), 0.45), 0.0, 1.0));
  float strength = 0.0;
  float radius = 0.16;

  if (below > 0.0) {
    vec2 then = past(across, below / u_ground * 2.0);
    float energy = smoothstep(0.2, 0.9, then.r);
    float lit = step(beat, 0.08 + 0.8 * energy);
    strength = mix(0.18 + 0.27 * energy, 0.5 + 0.5 * energy, lit);
    radius = mix(0.14, 0.22 + 0.14 * energy, lit);
    // A sudden sound flashes along the crest.
    float flash = smoothstep(0.08, 0.4, then.g) * (1.0 - smoothstep(8.0, 20.0, below));
    strength = max(strength, flash);
    radius = max(radius, 0.32 * flash);
    tint = mix(tint, u_colors[3], 0.7 * flash);
  } else if (center.y < heights.y) {
    // What the crest leaves behind when it falls, as bright as the band was and the longer ago the dimmer.
    float memory = 0.0;
    for (int back = 0; back < 8; back++) {
      float age = float(back) * 0.25;
      memory = max(memory, past(across, age).r * exp(-1.2 * age));
    }
    strength = step(chance, 0.75) * 0.8 * memory;
    radius = 0.15 + 0.1 * memory;
    tint = mix(tint, u_colors[0], 0.6 * (1.0 - memory));
  }
  // A sudden sound throws dots off the crest, which rise and fade.
  float above = center.y - heights.x;
  if (above > 0.0 && above < 26.0 && heights.x > 4.0) {
    float age = above / 70.0;
    float flux = past(across, age).g;
    float thrown = step(hash(cell + u_seed + 31.0), flux * 1.1) * step(0.08, flux) * (1.0 - above / 26.0);
    if (thrown > strength) {
      strength = thrown;
      radius = 0.27;
      tint = mix(u_colors[2], u_colors[3], 0.6);
    }
  }
  if (cell.y < 1.0) {
    // The ground is there in silence too.
    float edge = smoothstep(0.0, 0.18, across) * smoothstep(1.0, 0.82, across);
    float lit = step(chance, 0.12);
    strength = max(strength, edge * mix(0.35, 0.8, lit));
    radius = max(radius, mix(0.15, 0.26, lit * edge));
  }

  float far = length(px - center) / u_cell;
  float soft = 0.75 / (u_cell * u_dpr);
  float dot_ = strength * (1.0 - smoothstep(radius - soft, radius + soft, far));
  float halo = strength * strength * 0.34 * u_glow * exp(-far * far * 9.0) * step(0.2, radius);
  float haze = 0.13 * u_glow * smoothstep(-14.0, 26.0, texture(u_columns, vec2(across, 0.5)).r * u_ground - px.y)
    * smoothstep(2.0, 16.0, heights.x);
  float alpha = clamp(dot_ + (halo + haze) * mix(1.0, 0.75, u_light), 0.0, 1.0);
  color = vec4(tint * alpha, alpha);
}
`;

/** Grains on their way to a word. Attributes are in CSS pixels from the top left. */
const GRAIN_VERTEX = `#version 300 es
precision highp float;
layout(location = 0) in vec4 a_path;
layout(location = 1) in vec4 a_end;
uniform vec2 u_size;
uniform float u_dpr;
uniform float u_time;
uniform float u_glow;
out float v_strength;
out float v_loose;
out float v_core;

void main() {
  float age = (u_time - a_end.z) / ${float(TRAVEL)};
  float way = clamp(age, 0.0, 1.0);
  way = way * way * (3.0 - 2.0 * way);
  vec2 at = mix(mix(a_path.xy, a_path.zw, way), mix(a_path.zw, a_end.xy, way), way);
  float swing = sin(way * 3.14159);
  at += swing * 3.0 * vec2(sin(a_end.w * 40.0 + u_time * 5.0), cos(a_end.w * 63.0 + u_time * 4.0));
  float after = (age - 1.0) * ${float(TRAVEL / AFTERGLOW)};
  v_strength = step(0.0, age) * (1.0 - smoothstep(0.0, 1.0, after)) * (0.65 + 0.35 * a_end.w);
  // Off the crest at once; the color of the crest only at the very start.
  v_loose = smoothstep(0.0, 0.12, way);
  float core = mix(1.25, 0.75, way) * (0.8 + 0.4 * a_end.w);
  float reach = core + 3.5 * u_glow;
  v_core = core / reach;
  gl_Position = vec4(at.x / u_size.x * 2.0 - 1.0, 1.0 - at.y / u_size.y * 2.0, 0.0, 1.0);
  gl_PointSize = v_strength > 0.0 ? 2.0 * reach * u_dpr : 0.0;
}
`;

const GRAIN_FRAGMENT = `#version 300 es
precision highp float;
in float v_strength;
in float v_loose;
in float v_core;
${COLORS}
out vec4 color;

void main() {
  float far = length(gl_PointCoord - 0.5) * 2.0;
  if (far > 1.0) discard;
  float core = 1.0 - smoothstep(v_core * 0.8, v_core * 1.25, far);
  float halo = 0.3 * min(u_glow, 1.5) * pow(1.0 - far, 2.0);
  // White would vanish on a light background, so grains stay violet there.
  vec3 grain = mix(u_colors[2], mix(u_colors[3], u_colors[1], u_light), v_loose);
  vec3 around = mix(u_colors[2], u_colors[1], max(v_loose, u_light));
  float alpha = v_strength * max(core, halo);
  color = vec4(mix(around, grain, core) * alpha, alpha);
}
`;

export const LANDSCAPE_PROGRAM: SceneProgram = {
  name: "aurora-landscape", vertex: THINKING_LINE_VERTEX_SHADER, fragment: LANDSCAPE,
};
export const GRAIN_PROGRAM: SceneProgram = { name: "aurora-grains", vertex: GRAIN_VERTEX, fragment: GRAIN_FRAGMENT };
export const AURORA_PROGRAMS = [LANDSCAPE_PROGRAM, GRAIN_PROGRAM];
