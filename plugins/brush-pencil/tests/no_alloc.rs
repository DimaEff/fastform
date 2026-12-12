#![allow(
    unsafe_code,
    reason = "a test global allocator must implement `GlobalAlloc`, which is unsafe"
)]
#![allow(
    clippy::cast_precision_loss,
    reason = "the synthetic stream is built from small indices"
)]

//! `push` must not allocate: every buffer is reserved once in `create`
//! (`design/46 §3.2`, I4).

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use fastform_api::{BrushEngine, BrushParams, CommonBrushParams, GeometryBuf, Sample, Vertex};
use fastform_plugin_brush_pencil::Pencil;

const MAX_VERTICES: usize = 65_536;
const MAX_INDICES: usize = 196_656;

struct CountingAlloc;

// The counter is thread-local: `cargo test` runs the tests of one binary in
// parallel, and a sibling test's bookkeeping must not look like an allocation
// inside `push`. A `Cell` initialised with `const` does not allocate, so the
// counter cannot recurse into itself.
thread_local! {
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

fn note_allocation() {
    // TLS may already be torn down while a thread exits; losing a count then
    // cannot affect a live measurement.
    let _ = ALLOCATIONS.try_with(|counter| counter.set(counter.get() + 1));
}

// SAFETY: every method forwards to `System`, so the allocator contract is
// exactly the one the standard allocator already upholds. The counter only
// observes calls.
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note_allocation();
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: the caller upholds `GlobalAlloc::dealloc`'s contract.
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        note_allocation();
        // SAFETY: the caller upholds `GlobalAlloc::alloc_zeroed`'s contract.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        note_allocation();
        // SAFETY: the caller upholds `GlobalAlloc::realloc`'s contract.
        unsafe { System.realloc(pointer, layout, new_size) }
    }
}

#[global_allocator]
static COUNTER: CountingAlloc = CountingAlloc;

fn allocations() -> usize {
    ALLOCATIONS.with(Cell::get)
}

fn reset() {
    ALLOCATIONS.with(|counter| counter.set(0));
}

fn params() -> BrushParams<'static> {
    BrushParams {
        common: CommonBrushParams {
            size: 8.0,
            opacity: 0.9,
            color: 0x0011_2233,
            _reserved: 0,
        },
        extra: &[],
    }
}

fn sentinel_vertex() -> Vertex {
    Vertex {
        pos: [0.0; 2],
        width: 0.0,
        uv: [0.0; 2],
        color: 0,
    }
}

fn samples(count: usize) -> Vec<Sample> {
    (0..count)
        .map(|index| {
            let t = index as f32;
            Sample::new(
                t * 2.0,
                t * 0.5,
                0.2 + 0.8 * (t / count as f32),
                0.0,
                0.0,
                (index as u64 + 1) * 1_000,
            )
        })
        .collect()
}

#[test]
fn push_does_not_allocate() {
    let engine = Pencil;
    let mut stroke = engine.create(&params(), 0).expect("valid parameters");
    let mut vertices = vec![sentinel_vertex(); MAX_VERTICES];
    let mut indices = vec![0_u32; MAX_INDICES];
    let mut out = GeometryBuf::new(&mut vertices, &mut indices);
    let input = samples(480);

    reset();
    for batch in input.chunks(16) {
        stroke.push(batch, &mut out).expect("push succeeds");
    }
    stroke.push(&[], &mut out).expect("flush succeeds");
    let observed = allocations();

    assert_eq!(observed, 0, "push or flush allocated");
}

#[test]
fn create_may_allocate_but_finish_does_not() {
    let engine = Pencil;
    let mut stroke = engine.create(&params(), 0).expect("valid parameters");
    let mut vertices = vec![sentinel_vertex(); MAX_VERTICES];
    let mut indices = vec![0_u32; MAX_INDICES];
    let mut out = GeometryBuf::new(&mut vertices, &mut indices);
    let input = samples(32);
    stroke.push(&input, &mut out).expect("push succeeds");
    stroke.push(&[], &mut out).expect("flush succeeds");

    reset();
    let result = stroke.finish().expect("finish succeeds");
    let observed = allocations();

    assert_eq!(observed, 0, "finish allocated");
    assert!(result.vertex_count > 0);
}
