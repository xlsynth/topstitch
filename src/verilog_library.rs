// SPDX-License-Identifier: Apache-2.0

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use crate::mod_def::ImportContext;
use crate::{ModDef, Package, PackageView, ParserConfig};
use slang_rs::{Compilation, Error, LookupError};

/// One compilation shared by module and package queries. Imported modules and
/// package snapshots are owned; package views borrow this library.
///
/// ```
/// use topstitch::{PackageLookup, ParserConfig, Source, VerilogLibrary};
///
/// let sources = [Source::text(
///     "package sizes; parameter W = 4; endpackage
///      module sink(input [sizes::W-1:0] data); endmodule",
/// )];
/// let library = VerilogLibrary::from_config(&ParserConfig {
///     sources: &sources, ..Default::default()
/// })?;
/// let sink = library.module("sink")?;
/// let sizes = library.package("sizes")?;
/// assert_eq!(sink.get_port("data").io().width(), usize::try_from(sizes.parameter("W")?.as_ref())?);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct VerilogLibrary<'a> {
    compilation: Compilation,
    config: ParserConfig<'a>,
    import: OnceLock<Arc<ImportContext>>,
}

impl<'a> VerilogLibrary<'a> {
    /// Compile the sources once, without constructing any modules or packages.
    pub fn from_config(config: &ParserConfig<'a>) -> Result<Self, Error> {
        Ok(Self {
            compilation: config.compile()?,
            config: *config,
            import: OnceLock::new(),
        })
    }

    /// Names of the elaborated top modules available for import.
    pub fn module_names(&self) -> Result<Vec<String>, Error> {
        self.compilation.top_names()
    }

    /// Import one elaborated top and its optional hierarchy.
    ///
    /// Each lookup returns a fresh module with independent settings. Port-only
    /// imports from this library share a module identity and parameterization
    /// cache with the corresponding results of [`Self::modules`].
    ///
    /// Panics if the module contains ports that TopStitch cannot represent
    /// and `skip_unsupported` is disabled.
    pub fn module(&self, name: &str) -> Result<ModDef, LookupError> {
        ModDef::from_compilation(
            name,
            &self.compilation,
            self.import_context(),
            self.config.include_hierarchy,
        )
    }

    /// Import every elaborated top and its optional hierarchy. The same
    /// unsupported-port policy applies as for [`Self::module`].
    pub fn modules(&self) -> Result<Vec<ModDef>, Error> {
        ModDef::all_from_compilation(
            &self.compilation,
            self.import_context(),
            self.config.include_hierarchy,
        )
    }

    /// Retain the parser inputs only when importing modules.
    fn import_context(&self) -> &Arc<ImportContext> {
        self.import
            .get_or_init(|| Arc::new(ImportContext::new(self.config.to_owned_config())))
    }

    /// List user packages without extracting constants or types.
    pub fn package_names(&self) -> Result<Vec<String>, Error> {
        self.compilation.package_names()
    }

    /// Open a live package view without evaluating its members.
    pub fn package(&self, name: &str) -> Result<PackageView<'_>, LookupError> {
        self.compilation.package(name)
    }

    /// Snapshot every user package into owned Rust data.
    pub fn packages(&self) -> Result<HashMap<String, Package>, Error> {
        self.compilation.packages()
    }
}
