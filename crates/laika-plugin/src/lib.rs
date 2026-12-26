//! Bounded execution of the Laika v1 plug-in ABI. The guest has no host imports.

use wasmi::{
    Config, EnforcedLimits, Engine, Instance, Linker, Memory, Module, Store, StoreLimits,
    StoreLimitsBuilder, TypedFunc,
};

pub const MAX_MODULE_BYTES: usize = 2 * 1024 * 1024;
const MAX_MESSAGE_BYTES: usize = 64 * 1024;
const MEMORY_BYTES: usize = 8 * 1024 * 1024;
const FUEL: u64 = 1_000_000;

pub struct Guest {
    engine: Engine,
    module: Module,
}

impl Guest {
    pub fn compile(bytes: &[u8]) -> Result<Self, String> {
        if !bytes.starts_with(b"\0asm") || bytes.len() > MAX_MODULE_BYTES {
            return Err("Expected a binary WebAssembly module of at most 2 MiB.".into());
        }
        let mut config = Config::default();
        config
            .consume_fuel(true)
            .allow_start_fn(false)
            .ignore_custom_sections(true)
            .enforced_limits(EnforcedLimits::strict());
        let engine = Engine::new(&config);
        let module = Module::new(&engine, bytes).map_err(failed)?;
        if module.imports().next().is_some() {
            return Err("Laika plug-ins cannot import host functions or WASI.".into());
        }
        let guest = Self { engine, module };
        let (store, instance) = guest.instantiate()?;
        interface(&store, &instance)?;
        Ok(guest)
    }

    fn instantiate(&self) -> Result<(Store<StoreLimits>, Instance), String> {
        let limits = StoreLimitsBuilder::new()
            .memory_size(MEMORY_BYTES)
            .table_elements(2048)
            .instances(1)
            .memories(1)
            .tables(1)
            .trap_on_grow_failure(true)
            .build();
        let mut store = Store::new(&self.engine, limits);
        store.limiter(|limits| limits);
        store.set_fuel(FUEL).map_err(failed)?;
        let instance = Linker::new(&self.engine)
            .instantiate_and_start(&mut store, &self.module)
            .map_err(failed)?;
        Ok((store, instance))
    }

    /// Every call receives fresh memory and a fresh execution budget.
    pub fn call(&self, request: &[u8]) -> Result<Vec<u8>, String> {
        if request.len() > MAX_MESSAGE_BYTES {
            return Err("The plug-in request exceeds 64 KiB.".into());
        }
        let (mut store, instance) = self.instantiate()?;
        let (memory, allocate, run) = interface(&store, &instance)?;
        let length = request.len() as i32;
        let input = allocate.call(&mut store, length).map_err(failed)?;
        memory
            .write(&mut store, input as u32 as usize, request)
            .map_err(failed)?;
        let result = run.call(&mut store, (input, length)).map_err(failed)? as u64;
        let size = result as u32 as usize;
        let start = (result >> 32) as usize;
        if size == 0 || size > MAX_MESSAGE_BYTES {
            return Err("The plug-in must return between 1 byte and 64 KiB.".into());
        }
        let mut output = vec![0; size];
        memory.read(&store, start, &mut output).map_err(failed)?;
        Ok(output)
    }
}

type Interface = (Memory, TypedFunc<i32, i32>, TypedFunc<(i32, i32), i64>);

fn interface(store: &Store<StoreLimits>, instance: &Instance) -> Result<Interface, String> {
    let memory = instance
        .get_memory(store, "memory")
        .ok_or("The plug-in must export memory.")?;
    let allocate = instance
        .get_typed_func(store, "laika_alloc")
        .map_err(|_| "Expected laika_alloc(i32) → i32.")?;
    let run = instance
        .get_typed_func(store, "laika_run")
        .map_err(|_| "Expected laika_run(i32, i32) → i64.")?;
    Ok((memory, allocate, run))
}

fn failed(error: impl std::fmt::Display) -> String {
    format!("WebAssembly: {error}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guest(body: &str) -> Result<Guest, String> {
        let text = format!(
            r#"(module
            (memory (export "memory") 1)
            (func (export "laika_alloc") (param i32) (result i32) i32.const 1024)
            (func (export "laika_run") (param i32 i32) (result i64) {body})
            (data (i32.const 0) "ok"))"#
        );
        Guest::compile(&wat::parse_str(text).unwrap())
    }

    #[test]
    fn executes_a_binary_with_bounded_input_and_output() {
        let valid = guest("i64.const 2").unwrap();
        assert_eq!(valid.call(b"{}").unwrap(), b"ok");
        assert!(valid.call(&vec![0; MAX_MESSAGE_BYTES + 1]).is_err());
        assert!(guest("i64.const 65537").unwrap().call(b"{}").is_err());
    }

    #[test]
    fn imports_and_exhausted_fuel_are_rejected() {
        let bytes = wat::parse_str(r#"(module (import "example" "clock" (func)))"#).unwrap();
        assert!(
            Guest::compile(&bytes)
                .err()
                .unwrap()
                .contains("cannot import")
        );
        assert!(
            guest("(loop br 0) i64.const 2")
                .unwrap()
                .call(b"{}")
                .is_err()
        );
    }

    #[test]
    fn initial_memory_must_fit_within_the_store_limit() {
        let module = wat::parse_str(
            r#"(module
            (memory (export "memory") 129)
            (func (export "laika_alloc") (param i32) (result i32) i32.const 1024)
            (func (export "laika_run") (param i32 i32) (result i64) i64.const 1))"#,
        )
        .unwrap();
        assert!(Guest::compile(&module).is_err());
    }
}
