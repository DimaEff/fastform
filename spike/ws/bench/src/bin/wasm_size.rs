//! R7: размер wasm-инстанса — тот же `fastform_wasm.wasm`, что лежит в бандле, под той же
//! `wasmi` 2.0.0, что на устройстве (`spike/ws/ffi`).
//!
//! Печатает CSV: размер модуля, число страниц линейной памяти после инстанцирования, объявленные
//! минимум/максимум страниц и итог в КиБ. Лимит продукта — 64 МБ на инстанс (`design/40`, W8).
//!
//! Запуск: `wasm-size <module.wasm> <csv>`

use std::fs;
use std::process::ExitCode;

use wasmi::{Engine, Instance, Module, Store};

const PAGE_BYTES: u64 = 64 * 1024;
const LIMIT_KB: u64 = 64 * 1024;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 {
        eprintln!("usage: wasm-size <module.wasm> <csv>");
        return ExitCode::FAILURE;
    }
    match run(&args[1], &args[2]) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("wasm-size: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(path: &str, csv: &str) -> Result<(), String> {
    let bytes = fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let engine = Engine::default();
    let module = Module::new(&engine, &bytes).map_err(|e| format!("модуль не собран: {e}"))?;
    let mut store = Store::new(&engine, ());
    let instance = Instance::new(&mut store, &module, &[])
        .map_err(|e| format!("модуль не инстанцирован: {e}"))?;
    let memory = instance
        .get_memory(&store, "memory")
        .ok_or_else(|| "у модуля нет памяти".to_string())?;
    let ty = memory.ty(&store);
    let pages = memory.size(&store);
    let linear_kb = pages * PAGE_BYTES / 1024;
    let maximum = ty.maximum().map(|m| m.to_string()).unwrap_or_else(|| "нет".into());
    let verdict = if linear_kb <= LIMIT_KB { "влезает" } else { "не влезает" };
    let rows = [
        format!("размер_модуля,{},байт,файл {}", bytes.len(), path),
        format!("страниц_памяти,{},страница,64 КиБ на страницу", pages),
        format!("линейная_память,{},КиБ,после инстанцирования", linear_kb),
        format!("минимум_страниц,{},страница,объявлено модулем", ty.minimum()),
        format!("максимум_страниц,{},страница,объявлено модулем", maximum),
        format!("лимит_на_инстанс,{},КиБ,design/40 W8", LIMIT_KB),
        format!("итог,0,флаг,{}", verdict),
    ];
    let mut text = String::from("величина,значение,единица,комментарий\n");
    for row in rows {
        text.push_str(&row);
        text.push('\n');
    }
    fs::write(csv, text).map_err(|e| format!("{csv}: {e}"))?;
    println!(
        "R7: wasm-инстанс: модуль {} байт, память {} страниц = {} КиБ (объявлено {}..{}), лимит {} КиБ → {}",
        bytes.len(),
        pages,
        linear_kb,
        ty.minimum(),
        maximum,
        LIMIT_KB,
        verdict
    );
    Ok(())
}
