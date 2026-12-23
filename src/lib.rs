// SPDX-License-Identifier: Apache-2.0

mod pipeline;
pub use pipeline::PipelineConfig;
mod io;
pub use io::IO;

mod port;
pub use port::{Port, PortDecl};

mod port_slice;
pub use port_slice::{ConvertibleToPortSlice, ConvertibleToPortSliceVec, PortSlice};

mod connection;
pub use connection::connected_item::{ConnectedItem, Tieoff, Unused, Wire};
pub use connection::port_slice::PortSliceConnection;

mod mod_def;
use mod_def::ModDefCore;
pub use mod_def::ParameterType;
pub use mod_def::ParameterValue;
pub use mod_def::{
    BOTTOM_EDGE_INDEX, BoundingBox, CalculatedPlacement, ConvertibleToModDef, Coordinate,
    EAST_EDGE_INDEX, EdgeOrientation, EmitOptions, LEFT_EDGE_INDEX, Mat3, ModDef, NORTH_EDGE_INDEX,
    Orientation, PinOverlap, PinPlacementError, Placement, Polygon, RIGHT_EDGE_INDEX, Range,
    SOUTH_EDGE_INDEX, TOP_EDGE_INDEX, TrackDefinition, TrackDefinitions, TrackOrientation,
    WEST_EDGE_INDEX,
};
pub mod lefdef;
pub use lefdef::{LefDefOptions, MultiplePinShapesPolicy};

mod usage;
pub use usage::Usage;

mod mod_inst;
pub use mod_inst::ModInst;

mod validate;

mod intf;
pub use intf::Intf;

mod util;

mod funnel;
pub use funnel::Funnel;

mod data_type;
mod enum_value;
mod sv_layout;
use data_type::DataType;
pub use enum_value::{EnumValue, EnumValueConversionError};

mod packed;
pub use packed::{BitRange, PackedLayout, PackedView};

mod package;
pub use package::EnumMemberExt;

mod verilog_library;
pub use verilog_library::VerilogLibrary;

#[cfg(test)]
mod test_utils;

#[cfg(doctest)]
mod guide_examples {
    #[doc = include_str!("../docs/guide/connections.md")]
    mod connections {}
    #[doc = include_str!("../docs/guide/hierarchy.md")]
    mod hierarchy {}
    #[doc = include_str!("../docs/guide/feedthroughs.md")]
    mod feedthroughs {}
}

mod source;
pub use source::{Source, SourceText};

pub use mod_def::{ParserConfig, PhysicalPin, SpreadPinsOptions};
pub use slang_rs::{
    CheckLevel, ConstantValue, DiagnosticOptions, DiagnosticOverride, DiagnosticSeverity,
    HierarchyMode, IntegerConversionError, IntegerValue, LanguageVersion, LookupError, Package,
    PackageLookup, PackageView, TimeScale, TimeScaleMagnitude, TimeScaleValue, TimeUnit,
    TranslateOff, Type, WarningPolicy,
};

mod metadata;
pub use metadata::{Metadata, MetadataKey, MetadataValue};
