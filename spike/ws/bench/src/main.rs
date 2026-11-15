//! R3: стоимость границы WASM.
//!
//! Один и тот же дамп геометрии (формат — `spike/app/App/Dump.swift`) прогоняется двумя путями:
//! напрямую через `fastform_api::stroke_strip` и через `wasmi` по модулю `fastform-wasm`.
//! Сверяется побайтово (FNV-1a 64 над битами вершин) и меряется время вызова.
//!
//! Запуск: `bench <dump> <wasm> <csv>`

use std::fs;
use std::time::Instant;

use fastform_api::{stroke_strip, GeometryBuf, Sample, Vertex};
use wasmi::{Engine, Instance, Module, Store};

const WIDTH: f32 = 0.06;
const CHUNK: usize = 480;
const REPS_CHUNK: usize = 100;
const REPS_FULL: usize = 50;
const THRESHOLD_US: f64 = 800.0;

struct Stroke {
    kind: u32,
    samples: Vec<Sample>,
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn vertices_bytes(verts: &[Vertex], out: &mut Vec<u8>) {
    out.clear();
    for v in verts {
        out.extend_from_slice(&v.pos[0].to_bits().to_le_bytes());
        out.extend_from_slice(&v.pos[1].to_bits().to_le_bytes());
        out.extend_from_slice(&v.phase.to_bits().to_le_bytes());
        out.extend_from_slice(&v.alpha.to_bits().to_le_bytes());
    }
}

fn u32_at(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().unwrap())
}

fn f32_at(data: &[u8], at: usize) -> f32 {
    f32::from_bits(u32_at(data, at))
}

/// Разбор дампа R2. Точки вида переводятся в NDC так же, как в приложении (Double → Float),
/// иначе сравнивались бы разные входные данные.
fn load_dump(path: &str) -> Result<Vec<Stroke>, String> {
    let raw = fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    if raw.len() < 32 {
        return Err("файл короче заголовка".into());
    }
    if u32_at(&raw, 0) != 0x3244_4646 {
        return Err("magic не FFD2".into());
    }
    if u32_at(&raw, 4) != 1 {
        return Err("версия дампа не 1".into());
    }
    let stroke_count = u32_at(&raw, 8) as usize;
    let view_w = f32_at(&raw, 16) as f64;
    let view_h = f32_at(&raw, 20) as f64;
    if view_w <= 1.0 || view_h <= 1.0 {
        return Err("нулевой размер вида в заголовке".into());
    }

    let mut offset = 32;
    let mut strokes = Vec::with_capacity(stroke_count);
    for index in 0..stroke_count {
        if offset + 16 > raw.len() {
            return Err(format!("обрыв на заголовке штриха {}", index + 1));
        }
        let kind = u32_at(&raw, offset);
        let count = u32_at(&raw, offset + 4) as usize;
        offset += 16;
        if offset + count * 20 > raw.len() {
            return Err(format!("обрыв в штрихе {}", index + 1));
        }
        let mut samples = Vec::with_capacity(count);
        for i in 0..count {
            let at = offset + i * 20;
            let x = f32_at(&raw, at) as f64;
            let y = f32_at(&raw, at + 4) as f64;
            let pressure = f32_at(&raw, at + 8);
            let t = f64::from_bits(u64::from_le_bytes(raw[at + 12..at + 20].try_into().unwrap()));
            samples.push(Sample {
                x: (x / view_w * 2.0 - 1.0) as f32,
                y: (1.0 - y / view_h * 2.0) as f32,
                pressure,
                phase: if count > 1 { i as f32 / (count - 1) as f32 } else { 0.0 },
                t,
            });
        }
        offset += count * 20;
        if count >= 2 {
            strokes.push(Stroke { kind, samples });
        }
    }
    Ok(strokes)
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let index = ((sorted.len() as f64 * p).ceil() as usize).saturating_sub(1);
    sorted[index.min(sorted.len() - 1)]
}

fn summarize(values: &mut Vec<f64>) -> (f64, f64, f64) {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap());
    (percentile(values, 0.50), percentile(values, 0.99), *values.last().unwrap())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 4 {
        eprintln!("usage: bench <dump> <wasm> <csv>");
        std::process::exit(2);
    }
    let dump_path = &args[1];
    let wasm_path = &args[2];
    let csv_path = &args[3];

    let strokes = load_dump(dump_path).unwrap_or_else(|e| {
        eprintln!("R3: дамп не прочитан: {e}");
        std::process::exit(1);
    });
    if strokes.is_empty() {
        eprintln!("R3: в дампе нет штрихов");
        std::process::exit(1);
    }

    // --- WASM ---
    let wasm_bytes = fs::read(wasm_path).unwrap_or_else(|e| {
        eprintln!("R3: модуль не прочитан: {e}");
        std::process::exit(1);
    });
    let engine = Engine::default();
    let module = Module::new(&engine, &wasm_bytes[..]).unwrap_or_else(|e| {
        eprintln!("R3: модуль не скомпилирован: {e}");
        std::process::exit(1);
    });
    let mut store = Store::new(&engine, ());
    let instance = Instance::new(&mut store, &module, &[]).unwrap_or_else(|e| {
        eprintln!("R3: модуль не инстанцирован: {e}");
        std::process::exit(1);
    });
    let memory = instance
        .get_memory(&store, "memory")
        .expect("у модуля нет памяти");
    let in_ptr = instance
        .get_typed_func::<(), u32>(&mut store, "ff_input_ptr")
        .and_then(|f| f.call(&mut store, ()))
        .unwrap_or_else(|e| {
            eprintln!("R3: ff_input_ptr: {e}");
            std::process::exit(1);
        }) as usize;
    let out_ptr = instance
        .get_typed_func::<(), u32>(&mut store, "ff_out_ptr")
        .and_then(|f| f.call(&mut store, ()))
        .unwrap_or_else(|e| {
            eprintln!("R3: ff_out_ptr: {e}");
            std::process::exit(1);
        }) as usize;
    let stroke_fn = instance
        .get_typed_func::<(u32, f32), u32>(&mut store, "ff_stroke")
        .unwrap_or_else(|e| {
            eprintln!("R3: нет ff_stroke: {e}");
            std::process::exit(1);
        });
    let api_version = instance
        .get_typed_func::<(), u32>(&mut store, "ff_api_version")
        .and_then(|f| f.call(&mut store, ()))
        .unwrap_or_else(|e| {
            eprintln!("R3: нет ff_api_version: {e}");
            std::process::exit(1);
        });

    // --- сравнение геометрии ---
    let mut native_bytes = Vec::new();
    let mut wasm_bytes_out = Vec::new();
    let mut native_all = Vec::new();
    let mut wasm_all = Vec::new();
    let mut mismatches = 0usize;

    for (index, stroke) in strokes.iter().enumerate() {
        let mut native_buf = GeometryBuf::with_capacity(stroke.samples.len() * 2);
        let native_count = stroke_strip(&stroke.samples, WIDTH, &mut native_buf);
        vertices_bytes(native_buf.as_slice(), &mut native_bytes);
        native_all.extend_from_slice(&native_bytes);

        write_samples(&mut store, memory, in_ptr, &stroke.samples);
        let wasm_count = stroke_fn
            .call(&mut store, (stroke.samples.len() as u32, WIDTH))
            .unwrap_or_else(|e| {
                eprintln!("R3: ff_stroke упал на штрихе {}: {e}", index + 1);
                std::process::exit(1);
            }) as usize;
        let wasm_verts = read_vertices(&mut store, memory, out_ptr, wasm_count);
        vertices_bytes(&wasm_verts, &mut wasm_bytes_out);
        wasm_all.extend_from_slice(&wasm_bytes_out);

        if native_count != wasm_count || native_bytes != wasm_bytes_out {
            mismatches += 1;
            eprintln!(
                "R3: штрих {} разошёлся: native {} вершин, wasm {}",
                index + 1, native_count, wasm_count
            );
        }
    }

    println!(
        "R3: api_version={api_version}, штрихов {} (перо {}, палец {})",
        strokes.len(),
        strokes.iter().filter(|s| s.kind == 1).count(),
        strokes.iter().filter(|s| s.kind == 0).count()
    );
    if mismatches > 0 {
        println!("R3: геометрия РАЗОШЛАСЬ на {mismatches} штрихах");
    } else {
        println!(
            "R3: геометрия совпала побайтово на всех штрихах, FNV native={:016x} wasm={:016x}",
            fnv1a(&native_all),
            fnv1a(&wasm_all)
        );
    }

    // --- замеры ---
    let mut csv = String::from("mode,stroke,kind,n,path,reps,p50_us,p99_us,max_us\n");
    let mut chunk_native: Vec<f64> = Vec::new();
    let mut chunk_wasm: Vec<f64> = Vec::new();
    let mut full_native: Vec<f64> = Vec::new();
    let mut full_wasm: Vec<f64> = Vec::new();

    let mut native_tmp = GeometryBuf::with_capacity(1 << 15);

    // Окна по 480 сэмплов — то, на что ссылается порог `push p99 ≤ 0,8 мс`.
    for (index, stroke) in strokes.iter().enumerate() {
        if stroke.samples.len() < CHUNK {
            continue;
        }
        for (window, chunk) in stroke.samples.chunks_exact(CHUNK).enumerate() {
            for _ in 0..10 {
                let n = stroke_strip(chunk, WIDTH, std::hint::black_box(&mut native_tmp));
                std::hint::black_box(n);
            }
            let mut native_times = Vec::with_capacity(REPS_CHUNK);
            for _ in 0..REPS_CHUNK {
                let at = Instant::now();
                let n = stroke_strip(std::hint::black_box(chunk), WIDTH, std::hint::black_box(&mut native_tmp));
                native_times.push(at.elapsed().as_nanos() as f64 / 1000.0);
                std::hint::black_box(n);
            }
            write_samples(&mut store, memory, in_ptr, chunk);
            for _ in 0..10 {
                let n = stroke_fn.call(&mut store, (CHUNK as u32, WIDTH)).expect("ff_stroke");
                std::hint::black_box(n);
            }
            let mut wasm_times = Vec::with_capacity(REPS_CHUNK);
            for _ in 0..REPS_CHUNK {
                let at = Instant::now();
                let n = stroke_fn.call(&mut store, (CHUNK as u32, WIDTH)).expect("ff_stroke");
                wasm_times.push(at.elapsed().as_nanos() as f64 / 1000.0);
                std::hint::black_box(n);
            }
            let (n50, n99, nmax) = summarize(&mut native_times);
            let (w50, w99, wmax) = summarize(&mut wasm_times);
            chunk_native.push(n99);
            chunk_wasm.push(w99);
            csv.push_str(&format!(
                "chunk480,{},{},{},native,{},{n50:.1},{n99:.1},{nmax:.1}\n",
                index + 1, stroke.kind, CHUNK, REPS_CHUNK
            ));
            csv.push_str(&format!(
                "chunk480,{},{},{},wasm,{},{w50:.1},{w99:.1},{wmax:.1}\n",
                index + 1, stroke.kind, CHUNK, REPS_CHUNK
            ));
            let _ = window;
        }
    }

    // Полный штрих — то, что реально происходит при доставке события.
    for (index, stroke) in strokes.iter().enumerate() {
        for _ in 0..10 {
            let n = stroke_strip(&stroke.samples, WIDTH, std::hint::black_box(&mut native_tmp));
            std::hint::black_box(n);
        }
        let mut native_times = Vec::with_capacity(REPS_FULL);
        for _ in 0..REPS_FULL {
            let at = Instant::now();
            let n = stroke_strip(std::hint::black_box(stroke.samples.as_slice()), WIDTH, std::hint::black_box(&mut native_tmp));
            native_times.push(at.elapsed().as_nanos() as f64 / 1000.0);
            std::hint::black_box(n);
        }
        write_samples(&mut store, memory, in_ptr, &stroke.samples);
        for _ in 0..10 {
            let n = stroke_fn.call(&mut store, (stroke.samples.len() as u32, WIDTH)).expect("ff_stroke");
            std::hint::black_box(n);
        }
        let mut wasm_times = Vec::with_capacity(REPS_FULL);
        for _ in 0..REPS_FULL {
            let at = Instant::now();
            let n = stroke_fn.call(&mut store, (stroke.samples.len() as u32, WIDTH)).expect("ff_stroke");
            wasm_times.push(at.elapsed().as_nanos() as f64 / 1000.0);
            std::hint::black_box(n);
        }
        let (n50, n99, nmax) = summarize(&mut native_times);
        let (w50, w99, wmax) = summarize(&mut wasm_times);
        full_native.push(n99);
        full_wasm.push(w99);
        csv.push_str(&format!(
            "full,{},{},{},native,{},{n50:.1},{n99:.1},{nmax:.1}\n",
            index + 1,
            stroke.kind,
            stroke.samples.len(),
            REPS_FULL
        ));
        csv.push_str(&format!(
            "full,{},{},{},wasm,{},{w50:.1},{w99:.1},{wmax:.1}\n",
            index + 1,
            stroke.kind,
            stroke.samples.len(),
            REPS_FULL
        ));
    }

    fs::write(csv_path, csv).unwrap_or_else(|e| {
        eprintln!("R3: CSV не записан: {e}");
        std::process::exit(1);
    });

    let (c_n50, c_n99, _) = summarize(&mut chunk_native.clone());
    let (c_w50, c_w99, _) = summarize(&mut chunk_wasm.clone());
    let (f_n50, f_n99, _) = summarize(&mut full_native.clone());
    let (f_w50, f_w99, _) = summarize(&mut full_wasm.clone());

    println!(
        "R3: окно {CHUNK} сэмплов (по p99 окон, {} окон): native p50={c_n50:.1} мкс p99={c_n99:.1}; \
         wasm p50={c_w50:.1} p99={c_w99:.1}",
        chunk_wasm.len()
    );
    println!(
        "R3: полный штрих (по p99 штрихов, {} штрихов): native p50={f_n50:.1} мкс p99={f_n99:.1}; \
         wasm p50={f_w50:.1} p99={f_w99:.1}",
        full_wasm.len()
    );
    println!(
        "R3: W3: порог p99 ≤ {THRESHOLD_US:.0} мкс на {CHUNK} сэмплов, факт {c_w99:.1} мкс → {}",
        if c_w99 <= THRESHOLD_US { "выполнен" } else { "ПРОВАЛ" }
    );
    if mismatches == 0 {
        println!("R3: ПРИЁМКА ПРОЙДЕНА");
    } else {
        println!("R3: ПРИЁМКА НЕ ПРОЙДЕНА");
        std::process::exit(1);
    }
}

fn write_samples(store: &mut Store<()>, memory: wasmi::Memory, in_ptr: usize, samples: &[Sample]) {
    let bytes: &[u8] = unsafe {
        std::slice::from_raw_parts(samples.as_ptr() as *const u8, samples.len() * std::mem::size_of::<Sample>())
    };
    let data = memory.data_mut(store);
    data[in_ptr..in_ptr + bytes.len()].copy_from_slice(bytes);
}

fn read_vertices(store: &mut Store<()>, memory: wasmi::Memory, out_ptr: usize, count: usize) -> Vec<Vertex> {
    let data = memory.data_mut(store);
    let size = count * std::mem::size_of::<Vertex>();
    let mut verts = vec![Vertex::default(); count];
    unsafe {
        std::ptr::copy_nonoverlapping(data[out_ptr..out_ptr + size].as_ptr(), verts.as_mut_ptr() as *mut u8, size);
    }
    verts
}
