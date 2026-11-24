//! R12: «пустой» вызов через C ABI — только передача батча указателем.
//!
//! Нужен, чтобы отделить цену границы от цены геометрии. Полный вызов `ff_stroke_vertices`
//! на 1000 точек стоит несколько микросекунд, и наносекунды границы в нём не видны; этот вызов принимает
//! те же указатели и длину и не делает ничего, поэтому всё его время — цена перехода.
//!
//! Крейт намеренно `no_std` и без зависимостей: он линкуется в один бинарник вместе с продуктовой
//! статиблиблиотекой, а два экземпляра `std` дают на macOS 210 дублирующихся символов (проверено).
//! Структуры объявлены здесь заново, а не взяты из `fastform-api`, — layout тот же, и он
//! проверяется утверждением ниже.
//!
//! Функция не входит в продуктовый ABI и живёт только на стенде.

#![no_std]

use core::panic::PanicInfo;

/// То же, что `FFSample` в `fastform_spike.h`: 24 байта.
#[repr(C)]
pub struct R12Sample {
    pub x: f32,
    pub y: f32,
    pub pressure: f32,
    pub phase: f32,
    pub t: f64,
}

/// То же, что `FFVertex` в `fastform_spike.h`: 16 байт.
#[repr(C)]
pub struct R12Vertex {
    pub x: f32,
    pub y: f32,
    pub phase: f32,
    pub alpha: f32,
}

const _: () = assert!(core::mem::size_of::<R12Sample>() == 24);
const _: () = assert!(core::mem::size_of::<R12Vertex>() == 16);

/// Принимает батч и возвращает, сколько точек помещается в буфер. Геометрия не считается.
///
/// # Safety
/// Указатели либо нулевые (тогда возвращается 0), либо указывают на `count` инициализированных
/// `R12Sample` и на `cap` записываемых `R12Vertex` — как у `ff_stroke_vertices`.
#[no_mangle]
pub unsafe extern "C" fn ff_touch(
    samples: *const R12Sample,
    count: usize,
    out: *mut R12Vertex,
    cap: usize,
) -> usize {
    if samples.is_null() || out.is_null() {
        return 0;
    }
    if count < cap {
        count
    } else {
        cap
    }
}

extern "C" {
    fn abort() -> !;
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    unsafe { abort() }
}
