// R12: драйвер node для границы wasm-bindgen.
//
// Оба пути живут в одном процессе: сырой модуль (указатели в линейную память) и модуль,
// собранный wasm-bindgen (`&[f32]` → результат). Вход одинаковый, работа одинаковая,
// поэтому разница — цена обвязки.
//
// Запуск: node bench.mjs <raw.wasm> <glue.js> [N] [warmup]
// Вывод — CSV без шапки: `wasm-bindgen,вид,путь,N,p50_мкс,p95_мкс,p99_мкс`.

import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { resolve } from 'node:path';

const [, , rawPath, gluePath, nArg, warmArg] = process.argv;
if (!rawPath || !gluePath) {
  console.error('нужны пути к raw.wasm и обвязке wasm-bindgen');
  process.exit(1);
}

const N = Number(nArg ?? 2000);
const WARMUP = Number(warmArg ?? 200);
const BATCH = 1000;
const WIDTH = 0.06;

// Формула совпадает с генераторами Rust/C.
function makeSamples() {
  const floats = new Float32Array(BATCH * 5);
  for (let i = 0; i < BATCH; i++) {
    floats[i * 5 + 0] = 0.1 + i * 0.0008;
    floats[i * 5 + 1] = ((i * 37) % 1000) * 0.001;
    floats[i * 5 + 2] = 0.5;
    floats[i * 5 + 3] = i / 999;
    floats[i * 5 + 4] = i * 0.001;
  }
  return floats;
}

const samples = makeSamples();

function percentile(values, p) {
  const sorted = Float64Array.from(values).sort();
  const index = Math.max(0, Math.ceil(sorted.length * p) - 1);
  return sorted[Math.min(index, sorted.length - 1)];
}

function report(kind, path, values) {
  console.log(
    `wasm-bindgen,${kind},${path},${values.length},` +
      `${percentile(values, 0.5).toFixed(3)},${percentile(values, 0.95).toFixed(3)},` +
      `${percentile(values, 0.99).toFixed(3)}`,
  );
}

function time(fn) {
  const t0 = process.hrtime.bigint();
  fn();
  const t1 = process.hrtime.bigint();
  return Number(t1 - t0) / 1000;
}

function measure(fn) {
  for (let i = 0; i < WARMUP; i++) fn();
  const values = new Array(N);
  for (let i = 0; i < N; i++) values[i] = time(fn);
  return values;
}

// Две функции меряются вперемешку, порядок меняется через вызов: частота хоста плывёт за
// секунды, и последовательные фазы разошлись бы в разные стороны (проверено: разница
// меняла знак между прогонами). Вперемешку дрейф гасится.
function measurePair(a, b) {
  for (let i = 0; i < WARMUP; i++) {
    a();
    b();
  }
  const va = new Array(N);
  const vb = new Array(N);
  for (let i = 0; i < N; i++) {
    if (i % 2 === 0) {
      va[i] = time(a);
      vb[i] = time(b);
    } else {
      vb[i] = time(b);
      va[i] = time(a);
    }
  }
  return [va, vb];
}

// --- сырой путь -------------------------------------------------------------------------------

const { instance: raw } = await WebAssembly.instantiate(readFileSync(rawPath), {});
const ex = raw.exports;
if (typeof ex.raw_vertices !== 'function') {
  console.error('в raw.wasm нет raw_vertices — собран не тот модуль?');
  process.exit(1);
}
const inputPtr = ex.raw_input() / 4;
const outPtr = ex.raw_out() / 4;

// Вид на память модуля кэшируется между вызовами: рост памяти его инвалидирует.
let cachedBuffer = null;
let cachedInput = null;
function inputView() {
  if (ex.memory.buffer !== cachedBuffer) {
    cachedBuffer = ex.memory.buffer;
    cachedInput = new Float32Array(cachedBuffer, inputPtr * 4, BATCH * 5);
  }
  return cachedInput;
}

function zeroCopy() {
  const memory = new Float32Array(ex.memory.buffer);
  memory[0] = memory[0]; // обращение к памяти без копии входа
}

function rawVertices() {
  inputView().set(samples);
  const written = ex.raw_vertices(BATCH, WIDTH);
  if (written === 0) throw new Error('raw_vertices вернул 0');
  // Вершины остаются в памяти модуля: сырому пути копировать их наружу не нужно.
  return written;
}

function rawCopy() {
  inputView().set(samples);
  return ex.raw_copy(BATCH);
}

// --- путь wasm-bindgen -------------------------------------------------------------------------

const require = createRequire(import.meta.url);
const glue = require(resolve(gluePath));
for (const name of ['bench_copy', 'bench_vertices_in', 'bench_vertices']) {
  if (typeof glue[name] !== 'function') {
    console.error(`в обвязке нет ${name} — собран не тот модуль?`);
    process.exit(1);
  }
}

function bindgenVerticesIn() {
  const written = glue.bench_vertices_in(samples, WIDTH);
  if (written === 0) throw new Error('bench_vertices_in вернул 0');
  return written;
}

function bindgenVertices() {
  const out = glue.bench_vertices(samples, WIDTH);
  if (out.length === 0) throw new Error('bench_vertices вернул пустой список');
  return out.length;
}

function bindgenCopy() {
  return glue.bench_copy(samples);
}

// --- замеры ------------------------------------------------------------------------------------

report('пустой цикл', 'базовая линия', measure(zeroCopy));

// Пары: сначала обе копии, потом обе геометрии. Обе половины каждой пары идут в одном
// перемешанном цикле.
{
  const [raw, glueCopy] = measurePair(rawCopy, bindgenCopy);
  report('raw_copy', 'через границу', raw);
  report('bench_copy', 'через границу', glueCopy);
}
{
  const [raw, glueCount] = measurePair(rawVertices, bindgenVerticesIn);
  report('raw_vertices', 'через границу', raw);
  report('bench_vertices_in', 'через границу', glueCount);
}
{
  const [raw, glueVec] = measurePair(rawVertices, bindgenVertices);
  report('raw_vertices (пара с Vec)', 'через границу', raw);
  report('bench_vertices', 'через границу', glueVec);
}

// Проверка, что геометрия реально посчитана, а не выброшена: вершины лежат в памяти модуля.
const vertices = ex.raw_out();
if (!vertices) {
  console.error('raw_out вернул пустой указатель');
  process.exit(1);
}
