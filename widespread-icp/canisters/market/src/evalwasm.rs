// pinned_wasm oracle seats — deterministic evaluators executed
// in-canister (LCP pinned_wasm port; the interpreter is the AKK-chain
// L3 substrate, proven here first).
//
// ABI contract for evaluator modules:
//   - exports a linear memory named "memory"
//   - exports `evaluate(ptr: i32, len: i32) -> i32`
//     reads input JSON at [ptr, ptr+len) in memory; returns 1 = pass,
//     0 = fail, anything else = inconclusive
//   - determinism boundary = imports only: no imports are provided, so
//     a module that needs any host function simply fails to instantiate.
//     Fuel metering IS gas — a module that loops forever dies on fuel,
//     never on instruction count.
//
// A seat registers with `kind: "pinned_wasm"` + a wasm blob; the blob
// hash is pinned so the executed code is exactly what was audited —
// upgrade = re-register a new seat.

use serde_json::{json, Value};

/// Max fuel per evaluation — generous enough for real checks, small
/// enough that a loop can never stall a block.
const EVAL_FUEL: u64 = 1_000_000_000;
const EVAL_MEM_MAX_PAGES: u32 = 64; // 4 MiB cap

/// Run a pinned evaluator on input JSON. Returns the raw i32 verdict
/// or an error string — never panics on bad modules.
pub fn run_evaluator(wasm: &[u8], input: &[u8]) -> Result<i64, String> {
    let mut config = wasmi::Config::default();
    config.consume_fuel(true);
    let engine = wasmi::Engine::new(&config);
    let module = wasmi::Module::new(&engine, wasm)
        .map_err(|e| format!("bad module: {e}"))?;
    let mut store = wasmi::Store::new(&engine, ());
    store.set_fuel(EVAL_FUEL).map_err(|e| format!("fuel: {e}"))?;

    let linker = wasmi::Linker::new(&engine);
    #[allow(deprecated)]
    let instance = linker.instantiate(&mut store, &module)
        .map_err(|e| format!("instantiate: {e}"))?
        .start(&mut store)
        .map_err(|e| format!("start: {e}"))?;

    let memory = instance.get_memory(&store, "memory")
        .ok_or("module must export 'memory'")?;
    if input.len() > (EVAL_MEM_MAX_PAGES as usize) * 65536 {
        return Err("input exceeds evaluator memory cap".into());
    }
    memory.grow(&mut store,
        ((input.len() + 65535) / 65536) as u64)
        .map_err(|e| format!("memory grow: {e}"))?;
    memory.write(&mut store, 0, input)
        .map_err(|e| format!("memory write: {e}"))?;

    let eval = instance.get_typed_func::<(i32, i32), i32>(&store, "evaluate")
        .map_err(|e| format!("module must export evaluate(i32,i32)->i32: {e}"))?;
    let r = eval.call(&mut store, (0, input.len() as i32))
        .map_err(|e| format!("evaluate trapped (fuel?): {e}"))?;
    Ok(r as i64)
}

/// Verdict → leg result for evalCheck.
pub fn eval_leg(verdict: i64, note: &str) -> Value {
    json!({
        "pass": verdict == 1,
        "source": "pinned_wasm",
        "evidence": {"verdict": verdict, "note": note},
    })
}
