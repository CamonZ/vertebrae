import type { VoiceFrame } from "../../bindings";
import type { AppTheme, RendererScene, SceneFrame, SceneProgram } from "../../components/ThinkingLine";
import { GRAIN_FLOATS, MOST_GRAINS, strokePoints, WordFlights, type Place, type Point } from "./flights";
import { BANDS, COLUMNS, HISTORY, VoiceLandscape } from "./landscape";
import { accentPalette, colorStops } from "./palette";
import { GRAIN_PROGRAM, LANDSCAPE_PROGRAM } from "./shaders";
import { AURORA, seededRandom, type AuroraTuning } from "./tuning";

/** The highest crest, in CSS pixels. It stays below the text. */
export const GROUND = 72;
/** Room at both sides for the controls. */
const INSET = 52;
const CELL = 5.5;

export interface AuroraOptions {
  tuning?: AuroraTuning;
  /** The same seed, sound and words give the same picture. */
  seed?: number;
  /** Time passes only by `advance`, not by itself. */
  manual?: boolean;
}

interface GpuObjects {
  columns: WebGLTexture;
  history: WebGLTexture;
  buffer: WebGLBuffer;
  vertices: WebGLVertexArrayObject;
}

/** The landscape of a voice, and its grains that turn into words. */
export class AuroraScene implements RendererScene {
  private readonly landscape: VoiceLandscape;
  private readonly flights: WordFlights;
  private readonly random: () => number;
  private readonly tuning: AuroraTuning;
  private readonly seed: number;
  private readonly manual: boolean;
  private colors: Float32Array | null = null;
  /** The theme that `colors` are for. */
  private theme: AppTheme | null = null;
  private readonly data = new Float32Array(MOST_GRAINS * GRAIN_FLOATS);
  private grains = 0;
  private gpu: GpuObjects | null = null;
  private uniforms = new Map<string, WebGLUniformLocation | null>();
  private time = 0;
  private listening = false;
  /** Tells how much of each forming word is visible. */
  onReveal: (word: number, shown: number) => void = () => undefined;

  constructor({ tuning = AURORA, seed = Math.floor(Math.random() * 1_000), manual = false }: AuroraOptions = {}) {
    this.tuning = tuning;
    this.seed = seed;
    this.manual = manual;
    this.random = seededRandom(seed);
    this.landscape = new VoiceLandscape(tuning.smoothing);
    this.flights = new WordFlights(this.random);
  }

  get animate() {
    return !this.manual && (this.listening || this.flights.grains > 0 || !this.landscape.settled);
  }

  listen(listening: boolean) {
    this.listening = listening;
    if (!listening) this.landscape.hush();
  }

  hear(frame: VoiceFrame) { this.landscape.hear(frame); }

  /** Forms a new word at a place on a stage of the given size. */
  form(word: number, text: string, font: string, place: Place, stage: { width: number; height: number }) {
    const from = (): Point => {
      // Most come from the hills, wherever the pitch put them.
      const across = Array.from({ length: 4 }, () => 0.5 + (this.random() + this.random() - 1) * 0.42)
        .reduce((best, place) => (this.landscape.crestAt(place) > this.landscape.crestAt(best) ? place : best));
      const height = this.landscape.crestAt(across) * GROUND * (0.75 + 0.25 * this.random());
      return { x: INSET + across * (stage.width - 2 * INSET), y: stage.height - Math.max(height, 3) };
    };
    this.flights.launch(word, this.time, place, strokePoints(text, font, place, this.random), from);
    this.onReveal(word, this.flights.shown(word, this.time));
  }

  get forming() { return this.flights.words; }

  move(word: number, place: Place) { this.flights.move(word, place); }

  /** Shows a word at once, or forgets one that was revised away. */
  settle(word: number) {
    this.flights.drop(word);
    this.onReveal(word, 1);
  }

  advance(seconds: number) {
    this.time += seconds;
    this.landscape.advance(seconds);
    for (const word of this.flights.words) this.onReveal(word, this.flights.shown(word, this.time));
    this.flights.land(this.time);
  }

  private colorsFor(theme: AppTheme): Float32Array {
    if (this.colors && this.theme === theme) return this.colors;
    const { colors } = this.tuning;
    this.theme = theme;
    this.colors = colorStops(colors === "accent" ? accentPalette(theme) : colors);
    return this.colors;
  }

  draw({ gl, program, width, height, dpr, theme }: SceneFrame) {
    const colors = this.colorsFor(theme);
    const gpu = (this.gpu ??= createObjects(gl));
    const start = (source: SceneProgram) => {
      const linked = program(source);
      if (!linked) return null;
      gl.useProgram(linked);
      const uniform = (name: string) => {
        const key = `${source.name} ${name}`;
        if (!this.uniforms.has(key)) this.uniforms.set(key, gl.getUniformLocation(linked, name));
        return this.uniforms.get(key) ?? null;
      };
      gl.uniform2f(uniform("u_size"), width / dpr, height / dpr);
      gl.uniform1f(uniform("u_dpr"), dpr);
      gl.uniform1f(uniform("u_time"), this.time);
      gl.uniform1f(uniform("u_light"), theme.light ? 1 : 0);
      gl.uniform1f(uniform("u_glow"), this.tuning.glow);
      gl.uniform3fv(uniform("u_colors"), colors);
      return uniform;
    };

    const ground = start(LANDSCAPE_PROGRAM);
    if (ground) {
      const { columns, history, row, betweenRows } = this.landscape;
      upload(gl, 0, gpu.columns, COLUMNS, 1, columns);
      upload(gl, 1, gpu.history, BANDS, HISTORY, history);
      gl.uniform1i(ground("u_columns"), 0);
      gl.uniform1i(ground("u_history"), 1);
      gl.uniform1f(ground("u_row"), row + betweenRows - 1);
      gl.uniform1f(ground("u_seed"), this.seed);
      gl.uniform1f(ground("u_cell"), CELL / this.tuning.density);
      gl.uniform1f(ground("u_ground"), GROUND);
      gl.uniform1f(ground("u_inset"), INSET);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
    }

    if (this.flights.changed) {
      this.grains = this.flights.write(this.data);
      gl.bindBuffer(gl.ARRAY_BUFFER, gpu.buffer);
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, this.data, 0, this.grains * GRAIN_FLOATS);
    }
    if (this.grains > 0 && start(GRAIN_PROGRAM)) {
      gl.bindVertexArray(gpu.vertices);
      gl.enable(gl.BLEND);
      gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
      gl.drawArrays(gl.POINTS, 0, this.grains);
      gl.disable(gl.BLEND);
    }
  }

  release(gl: WebGL2RenderingContext | null) {
    if (gl && this.gpu) {
      gl.deleteTexture(this.gpu.columns);
      gl.deleteTexture(this.gpu.history);
      gl.deleteBuffer(this.gpu.buffer);
      gl.deleteVertexArray(this.gpu.vertices);
    }
    this.gpu = null;
    this.uniforms.clear();
    // The next buffer starts empty.
    this.flights.changed = true;
  }
}

function createObjects(gl: WebGL2RenderingContext): GpuObjects {
  const texture = (repeat: boolean) => {
    const created = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, created);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, repeat ? gl.REPEAT : gl.CLAMP_TO_EDGE);
    return created;
  };
  const columns = texture(false);
  const history = texture(true);
  const vertices = gl.createVertexArray();
  const buffer = gl.createBuffer();
  gl.bindVertexArray(vertices);
  gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
  gl.bufferData(gl.ARRAY_BUFFER, MOST_GRAINS * GRAIN_FLOATS * 4, gl.DYNAMIC_DRAW);
  for (const location of [0, 1]) {
    gl.enableVertexAttribArray(location);
    gl.vertexAttribPointer(location, 4, gl.FLOAT, false, GRAIN_FLOATS * 4, location * 16);
  }
  // The landscape needs none. Its triangle comes from the vertex numbers.
  gl.bindVertexArray(null);
  return { columns, history, buffer, vertices };
}

/** Two bytes per texel. */
function upload(
  gl: WebGL2RenderingContext, unit: number, texture: WebGLTexture, width: number, height: number, data: Uint8Array,
) {
  gl.activeTexture(gl.TEXTURE0 + unit);
  gl.bindTexture(gl.TEXTURE_2D, texture);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.RG8, width, height, 0, gl.RG, gl.UNSIGNED_BYTE, data);
}
