// SPDX-License-Identifier: Apache-2.0

use std::sync::Arc;

use crate::packed::Shape;

/// The packed width and optional wiring shape of an imported hardware type.
#[derive(Debug, PartialEq)]
pub(crate) struct DataType {
    pub(crate) width: Option<usize>,
    pub(crate) shape: Option<Arc<Shape>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PackageLookup, PackedLayout, ParserConfig, Source, VerilogLibrary};

    impl From<&PackedLayout> for DataType {
        /// Describes a native layout for comparison with an imported type.
        fn from(layout: &PackedLayout) -> Self {
            Self {
                width: Some(layout.width()),
                shape: layout.shape.retained(),
            }
        }
    }

    #[test]
    fn native_layouts_match_imported_type_descriptions() {
        let sources = [Source::text(
            "package p;
                typedef logic flag_t;
                typedef struct packed { logic valid; logic [2:0] tag; } header_t;
             endpackage",
        )];
        let lib = VerilogLibrary::from_config(&ParserConfig {
            sources: &sources,
            ..Default::default()
        })
        .unwrap();
        let p = lib.package("p").unwrap();
        let flag = PackedLayout::bits(1);
        let tag = PackedLayout::array_of(&flag, 3);
        let header = PackedLayout::structure("header", [("valid", flag.clone()), ("tag", tag)]);

        assert_eq!(
            DataType::from(&flag),
            DataType::from_sv_type(p.ty("flag_t").unwrap().into_owned())
        );
        assert_eq!(
            DataType::from(&header),
            DataType::from_sv_type(p.ty("header_t").unwrap().into_owned())
        );
    }
}
