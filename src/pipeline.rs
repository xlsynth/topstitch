// SPDX-License-Identifier: Apache-2.0

use crate::mod_def::{ModuleIdentity, ParameterSpec};
use crate::{IO, ModDef, ParameterType, Usage};
use indexmap::IndexMap;
use num_bigint::BigInt;

#[derive(Debug, Clone)]
pub struct PipelineConfig {
    pub clk: String,
    pub depth: usize,
    /// Exact instance name for a port or port slice, or a prefix for an interface.
    /// Interface pipelines append the function name, so `align` becomes
    /// `align_data` for function `data`, even for a one-signal interface.
    /// Crossovers use the function on the calling interface. `None` uses automatic naming.
    pub name: Option<String>,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        PipelineConfig {
            clk: "clk".to_string(),
            depth: 0,
            name: None,
        }
    }
}

impl PipelineConfig {
    /// Returns a copy with the given [`name`](Self::name) for a port or prefix for an interface.
    #[must_use]
    pub fn named(&self, name: impl Into<String>) -> Self {
        Self {
            clk: self.clk.clone(),
            depth: self.depth,
            name: Some(name.into()),
        }
    }

    /// Expand an interface pipeline prefix for one function.
    pub(crate) fn for_function(&self, function: &str) -> Self {
        match &self.name {
            Some(prefix) => self.named(format!("{prefix}_{function}")),
            None => self.clone(),
        }
    }

    /// Builds the same fixed-interface delay used by pipelined connections.
    /// Use this for manual instances alongside [`Port::connect_pipeline`](crate::Port::connect_pipeline).
    pub fn to_mod_def(&self, width: usize) -> ModDef {
        let mod_def = ModDef::new("br_delay_nr");
        mod_def.add_port("clk", IO::Input(1));
        mod_def.add_port("in", IO::Input(width));
        mod_def.add_port("out", IO::Output(width));
        mod_def.add_port("out_stages", IO::Output(width * (self.depth + 1)));

        let mut parameters = IndexMap::new();
        parameters.insert(
            "Width".to_string(),
            ParameterSpec::Integer {
                value: BigInt::from(width),
                ty: ParameterType::Unsigned(32),
            },
        );
        parameters.insert(
            "NumStages".to_string(),
            ParameterSpec::Integer {
                value: BigInt::from(self.depth),
                ty: ParameterType::Unsigned(32),
            },
        );

        {
            let mut core = mod_def.core.write();
            core.parameters = parameters;
            core.identity = ModuleIdentity::BuiltinDelay;
            core.usage = Usage::EmitNothingAndStop;
        }

        mod_def
    }
}

impl ModDef {
    /// Resolve an exact instance name or allocate one that avoids occupied declarations and the clock.
    pub(crate) fn resolve_pipeline_instance_name(&self, pipeline: &PipelineConfig) -> String {
        if let Some(inst_name) = pipeline.name.as_ref() {
            // Explicit name provided: validate uniqueness
            let core = self.core.read();
            assert!(
                !core.instances.contains_key(inst_name),
                "Cannot use pipeline instance name {}, since that instance name is already used in module definition {}.",
                inst_name,
                core.name
            );
            assert!(
                inst_name != &pipeline.clk,
                "Name collision in module {}: pipeline instance {inst_name} conflicts with its clock port.",
                core.name
            );
            inst_name.clone()
        } else {
            // Otherwise generate a unique name using the module-local counter
            let mut core = self.core.write();
            loop {
                let name = format!("pipeline_conn_{}", core.pipeline_counter.next().unwrap());
                let occupied = core.instances.contains_key(&name)
                    || core.ports.contains_key(&name)
                    || core.specified_net_names.contains(&name)
                    || name == pipeline.clk;
                if !occupied {
                    break name;
                }
            }
        }
    }
}
