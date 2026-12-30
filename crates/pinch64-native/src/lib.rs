// SPDX-License-Identifier: GPL-3.0-or-later

//! Compiles guest code for the host with Cranelift. RSP blocks run on a
//! borrowed register file, and CPU functions on the state that their caller
//! lays out. No guest value supplies a host pointer.

#![deny(unsafe_op_in_unsafe_fn)]

use cranelift_codegen::settings::{self, Configurable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{Module, ModuleError, default_libcall_names};

pub mod cpu;
pub mod rsp;

/// Only a failed publication rules out further compilation.
/// Rejection during validation or lowering is specific to the attempted plan.
#[derive(Debug, Eq, PartialEq)]
pub enum CompileError {
    Code(String),
    Publication(String),
}

impl From<&'static str> for CompileError {
    fn from(reason: &'static str) -> Self {
        Self::Code(reason.to_owned())
    }
}

impl From<String> for CompileError {
    fn from(reason: String) -> Self {
        Self::Code(reason)
    }
}

impl std::fmt::Display for CompileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Code(reason) | Self::Publication(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for CompileError {}

// Boxed, so that a host reaches the next compiled code through few cache lines.
struct Allocation(Option<Box<JITModule>>);

impl Drop for Allocation {
    fn drop(&mut self) {
        if let Some(module) = self.0.take() {
            // SAFETY: Entry points never leave their owners. Each synchronous
            // call borrows its owner, so no code can be executing during Drop.
            unsafe { module.free_memory() };
        }
    }
}

/// A JIT module for the host ISA. Match the released JIT defaults for
/// relocation. Build the host ISA explicitly so an unsupported host can
/// return to ordinary execution.
fn host_module() -> Result<Allocation, String> {
    let mut flags = settings::builder();
    flags.set("opt_level", "speed").expect("Cranelift setting");
    // The IR verifier is a development check and nearly half of
    // Cranelift's compile time. Debug builds and their tests keep it.
    flags
        .set("enable_verifier", &cfg!(debug_assertions).to_string())
        .expect("Cranelift setting");
    flags
        .set("use_colocated_libcalls", "false")
        .expect("Cranelift setting");
    flags
        .set(
            "is_pic",
            if cfg!(target_arch = "x86_64") {
                "true"
            } else {
                "false"
            },
        )
        .expect("Cranelift setting");
    let isa = cranelift_native::builder()?
        .finish(settings::Flags::new(flags))
        .map_err(|error| error.to_string())?;
    let builder = JITBuilder::with_isa(isa, default_libcall_names());
    Ok(Allocation(Some(Box::new(JITModule::new(builder)))))
}

fn definition_error(error: ModuleError) -> CompileError {
    // The JIT allocates executable storage during definition. A host may
    // refuse that allocation before we ever get to finalization.
    match error {
        ModuleError::Allocation { .. } => CompileError::Publication(error.to_string()),
        _ => CompileError::Code(error.to_string()),
    }
}

fn finish_code(
    module: &mut JITModule,
    id: cranelift_module::FuncId,
    context: &mut cranelift_codegen::Context,
) -> Result<(*const u8, usize), CompileError> {
    module
        .define_function(id, context)
        .map_err(definition_error)?;
    module
        .finalize_definitions()
        .map_err(|error| CompileError::Publication(error.to_string()))?;
    let code_bytes = context
        .compiled_code()
        .expect("defined function")
        .code_buffer()
        .len();
    let address = module.get_finalized_function(id);
    Ok((address, code_bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jit_storage_failure_stops_publication_but_unsupported_code_does_not() {
        let refused = ModuleError::Allocation {
            err: std::io::ErrorKind::PermissionDenied.into(),
        };
        let unsupported = ModuleError::Compilation(cranelift_codegen::CodegenError::Unsupported(
            "unsupported operation".into(),
        ));
        assert!(matches!(
            definition_error(refused),
            CompileError::Publication(_)
        ));
        assert!(matches!(
            definition_error(unsupported),
            CompileError::Code(_)
        ));
    }
}
