// SPDX-License-Identifier: Apache-2.0

use std::sync::Arc;

use crate::mod_def::ModuleIdentity;
use crate::{ModDef, ModDefCore, Usage};

/// A representative reference and its instance path for diagnostics.
struct ModuleUse {
    module: ModDef,
    path: String,
}

/// All references to one Verilog module name in the emitted hierarchy.
#[derive(Default)]
pub(super) struct ModuleBinding {
    without_overrides: Option<ModuleUse>,
    with_overrides: Option<ModuleUse>,
    stub_at: Option<String>,
}

impl ModuleBinding {
    /// Check every reference and emit each requested definition at most once.
    pub(super) fn register(&mut self, module: &ModDef, core: &ModDefCore, path: &str) -> bool {
        // Keep a reference without overrides for checking the default port widths,
        // even when the first instance had explicit parameters.
        if let Some(previous) = self
            .without_overrides
            .as_ref()
            .or(self.with_overrides.as_ref())
        {
            if Arc::ptr_eq(&previous.module.core, &module.core) {
                return false;
            }
            previous.check_identity(core, path);
        }
        let representative = if core.parameters.is_empty() {
            &mut self.without_overrides
        } else {
            &mut self.with_overrides
        };
        representative.get_or_insert_with(|| ModuleUse {
            module: module.clone(),
            path: path.to_owned(),
        });

        if core.usage == Usage::EmitDefinitionAndDescend {
            assert!(
                core.parameters.is_empty(),
                "Cannot emit a full definition for {} at {path} with parameter overrides",
                core.name
            );
            return true;
        }

        let emit_stub = core.usage == Usage::EmitStubAndStop && self.stub_at.is_none();
        if emit_stub {
            self.stub_at = Some(path.to_owned());
        }
        // Stubs declare only ports, so any parameter override would emit invalid SV.
        // Once imported stubs preserve parameter declarations (#177), check each
        // instance against the stub's parameters and fixed port widths instead.
        if let (Some(stub), Some(instance)) = (&self.stub_at, &self.with_overrides) {
            panic!(
                "Reference at {} overrides parameters on emitted stub {} at {stub}, which declares none",
                instance.path, core.name
            );
        }
        emit_stub
    }
}

impl ModuleUse {
    /// Check a distinct core against a previous use of this name.
    fn check_identity(&self, core: &ModDefCore, path: &str) {
        // The previous use may be an ancestor still locked by emit_recursive.
        let previous = self.module.core.read_recursive();
        let same = match (&previous.identity, &core.identity) {
            (ModuleIdentity::Imported(a), ModuleIdentity::Imported(b)) => Arc::ptr_eq(a, b),
            #[cfg(feature = "block-ir")]
            (ModuleIdentity::BlockIr(a), ModuleIdentity::BlockIr(b)) => Arc::ptr_eq(a, b),
            (ModuleIdentity::BuiltinDelay, ModuleIdentity::BuiltinDelay) => true,
            // Distinct native definitions and mixed identities never match.
            _ => false,
        };
        if !same {
            let hint = if matches!(previous.identity, ModuleIdentity::BuiltinDelay)
                || matches!(core.identity, ModuleIdentity::BuiltinDelay)
            {
                "Use PipelineConfig::to_mod_def for manual delays alongside connect_pipeline."
            } else {
                "Reuse one ModDef or import from the same library."
            };
            panic!(
                "Two distinct modules with the same name: {} at {} and {path}. {hint}",
                core.name, self.path
            );
        }

        // Even two lookups from one library can be wired differently.
        assert!(
            previous.usage != Usage::EmitDefinitionAndDescend
                && core.usage != Usage::EmitDefinitionAndDescend,
            "A generated definition of {} must use the same ModDef at {} and {path}",
            core.name,
            self.path
        );

        // ParserConfig parameters can change the initial port widths, but
        // parameterize(&[]) discards them. Both instances emit without overrides.
        if previous.parameters.is_empty() && core.parameters.is_empty() {
            assert!(
                previous.ports.len() == core.ports.len()
                    && previous.ports.iter().all(|(name, port)| {
                        core.ports
                            .get(name)
                            .is_some_and(|other| port.io == other.io)
                    }),
                "Incompatible unparameterized references to {} at {} and {path}",
                core.name,
                self.path
            );
        }
    }
}
