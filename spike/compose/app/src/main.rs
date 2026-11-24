//! Приложение W7: зовёт каждый из 30 плагинов по одному разу.

use compose_core::{Plugin, INPUT};
use compose_plugin01::Plugin01;
use compose_plugin02::Plugin02;
use compose_plugin03::Plugin03;
use compose_plugin04::Plugin04;
use compose_plugin05::Plugin05;
use compose_plugin06::Plugin06;
use compose_plugin07::Plugin07;
use compose_plugin08::Plugin08;
use compose_plugin09::Plugin09;
use compose_plugin10::Plugin10;
use compose_plugin11::Plugin11;
use compose_plugin12::Plugin12;
use compose_plugin13::Plugin13;
use compose_plugin14::Plugin14;
use compose_plugin15::Plugin15;
use compose_plugin16::Plugin16;
use compose_plugin17::Plugin17;
use compose_plugin18::Plugin18;
use compose_plugin19::Plugin19;
use compose_plugin20::Plugin20;
use compose_plugin21::Plugin21;
use compose_plugin22::Plugin22;
use compose_plugin23::Plugin23;
use compose_plugin24::Plugin24;
use compose_plugin25::Plugin25;
use compose_plugin26::Plugin26;
use compose_plugin27::Plugin27;
use compose_plugin28::Plugin28;
use compose_plugin29::Plugin29;
use compose_plugin30::Plugin30;

fn main() {
    let mut value = INPUT;
    let plugins: Vec<Box<dyn Plugin>> = vec![
        Box::new(Plugin01),
        Box::new(Plugin02),
        Box::new(Plugin03),
        Box::new(Plugin04),
        Box::new(Plugin05),
        Box::new(Plugin06),
        Box::new(Plugin07),
        Box::new(Plugin08),
        Box::new(Plugin09),
        Box::new(Plugin10),
        Box::new(Plugin11),
        Box::new(Plugin12),
        Box::new(Plugin13),
        Box::new(Plugin14),
        Box::new(Plugin15),
        Box::new(Plugin16),
        Box::new(Plugin17),
        Box::new(Plugin18),
        Box::new(Plugin19),
        Box::new(Plugin20),
        Box::new(Plugin21),
        Box::new(Plugin22),
        Box::new(Plugin23),
        Box::new(Plugin24),
        Box::new(Plugin25),
        Box::new(Plugin26),
        Box::new(Plugin27),
        Box::new(Plugin28),
        Box::new(Plugin29),
        Box::new(Plugin30),
    ];
    for plugin in &plugins {
        value = plugin.apply(value);
    }
    let names: Vec<&str> = plugins.iter().map(|p| p.name()).collect();
    println!("плагинов {}: {}; значение {value}", names.len(), names.join(","));
}
