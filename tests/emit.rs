// SPDX-License-Identifier: Apache-2.0

use topstitch::*;

#[rstest::rstest]
#[should_panic(expected = "at Parent.external_u and Parent.generated_u")]
#[case::external_first(true)]
#[should_panic(expected = "at Parent.generated_u and Parent.external_u")]
#[case::generated_first(false)]
fn rejects_external_and_generated_modules_with_the_same_name(#[case] external_first: bool) {
    let external =
        ModDef::from_verilog("Leaf", "module Leaf(output q); assign q = 0; endmodule").unwrap();
    let generated = ModDef::new("Leaf");
    generated.add_port("q", IO::Output(1)).tieoff(1);

    let top = ModDef::new("Parent");
    let mut children = [(&external, "external_u"), (&generated, "generated_u")];
    if !external_first {
        children.reverse();
    }
    for (child, name) in children {
        top.instantiate(child, Some(name), None)
            .get_port("q")
            .unused();
    }
    top.emit(EmitOptions::default());
}

/// Places leaves under different parents so binding is checked across the emitted file.
fn emit_leaves(leaves: &[&ModDef]) -> String {
    let top = ModDef::new("Top");
    for (i, leaf) in leaves.iter().enumerate() {
        let wrapper = leaf.wrap(Some(&format!("Wrapper{i}")), Some("u"));
        let inst = top.instantiate(&wrapper, Some(&format!("branch{i}")), None);
        for port in inst.get_ports(None) {
            port.unused_or_tieoff(0);
        }
    }
    top.emit(Default::default())
}

#[test]
#[should_panic(
    expected = "Two distinct modules with the same name: Leaf at Top.branch0.u and Top.branch1.u"
)]
fn distinct_generated_definitions_conflict_across_hierarchy_branches() {
    let first = ModDef::new("Leaf");
    first.add_port("q", IO::Output(1)).tieoff(0);
    let second = ModDef::new("Leaf");
    second.add_port("q", IO::Output(1)).tieoff(1);
    emit_leaves(&[&first, &second]);
}

#[test]
#[should_panic(
    expected = "A generated definition of Leaf must use the same ModDef at Top.branch0.u and Top.branch1.u"
)]
fn shared_import_does_not_make_independently_wired_bodies_identical() {
    let sources = [Source::text("module Leaf(output q); endmodule")];
    let library = VerilogLibrary::from_config(&ParserConfig {
        sources: &sources,
        ..Default::default()
    })
    .unwrap();
    let first = library.module("Leaf").unwrap();
    let second = library.module("Leaf").unwrap();
    for (leaf, value) in [(&first, 0), (&second, 1)] {
        leaf.set_usage(Usage::EmitDefinitionAndDescend);
        leaf.get_port("q").tieoff(value);
    }
    emit_leaves(&[&first, &second]);
}

#[test]
fn shared_generated_definition_is_emitted_once_across_hierarchy_branches() {
    let leaf = ModDef::new("Leaf");
    leaf.add_port("q", IO::Output(1)).tieoff(1);
    let sv = emit_leaves(&[&leaf, &leaf]);
    assert_eq!(sv.matches("module Leaf(").count(), 1);
    let sources = [Source::text(sv)];
    let top = VerilogLibrary::from_config(&ParserConfig {
        sources: &sources,
        tops: &["Top"],
        include_hierarchy: true,
        ..Default::default()
    })
    .unwrap()
    .module("Top")
    .unwrap();
    let leaves: Vec<_> = top
        .report_all_instances()
        .into_iter()
        .filter(|(name, _)| name == "Leaf")
        .collect();
    assert_eq!(
        leaves,
        vec![
            ("Leaf".to_string(), "Top.branch0.u".to_string()),
            ("Leaf".to_string(), "Top.branch1.u".to_string())
        ]
    );
}

#[test]
#[should_panic(
    expected = "Two distinct modules with the same name: Leaf at Top.branch0.u and Top.branch1.u"
)]
fn distinct_native_modules_remain_distinct_when_marked_external() {
    let first = ModDef::new("Leaf");
    let second = ModDef::new("Leaf");
    first.set_usage(Usage::EmitNothingAndStop);
    second.set_usage(Usage::EmitNothingAndStop);
    emit_leaves(&[&first, &second]);
}

#[test]
#[should_panic(
    expected = "Two distinct modules with the same name: Leaf at Top.branch0.u and Top.branch1.u"
)]
fn independent_imports_conflict_even_with_identical_sources() {
    let rtl = "module Leaf(output q); endmodule";
    let first = ModDef::from_verilog("Leaf", rtl).unwrap();
    let second = ModDef::from_verilog("Leaf", rtl).unwrap();
    emit_leaves(&[&first, &second]);
}

#[test]
#[should_panic(expected = "Two distinct modules with the same name: Leaf")]
fn different_overrides_do_not_hide_independent_imports() {
    let rtl = "module Leaf #(parameter W=1)(output [W-1:0] q); endmodule";
    let first = ModDef::from_verilog("Leaf", rtl).unwrap();
    let second = ModDef::from_verilog("Leaf", rtl).unwrap();
    emit_leaves(&[
        &first.parameterize(&[("W", 4)]),
        &second.parameterize(&[("W", 8)]),
    ]);
}

const DELAY_RTL: &str = "module br_delay_nr #(parameter int Width=1, NumStages=1)(
    input clk, input [Width-1:0] in, output [Width-1:0] out,
    output [Width*(NumStages+1)-1:0] out_stages
); endmodule";

#[test]
fn manual_delay_with_taps_and_pipelined_connection_share_one_definition() {
    let top = ModDef::new("Top");
    let clk = top.add_port("clk", IO::Input(1));
    let data = top.add_port("data", IO::Input(8));
    let manual = PipelineConfig {
        depth: 2,
        ..Default::default()
    }
    .to_mod_def(8);
    let delay = top.instantiate(&manual, Some("tapped"), None);
    delay.get_port("clk").connect(&clk);
    delay.get_port("in").connect(&data);
    delay.get_port("out").unused();
    top.add_port("taps", IO::Output(24))
        .connect(&delay.get_port("out_stages"));

    top.add_port("q", IO::Output(4)).connect_pipeline(
        &data.slice(3, 0),
        PipelineConfig {
            depth: 1,
            ..Default::default()
        },
    );

    let sv = top.emit(Default::default());
    assert_eq!(sv.matches("br_delay_nr #(").count(), 2);
    assert!(!sv.contains("module br_delay_nr"));
    ModDef::from_verilog("Top", format!("{DELAY_RTL}\n{sv}")).unwrap();
}

#[rstest::rstest]
#[case::imported(true)]
#[case::native(false)]
#[should_panic(
    expected = "br_delay_nr at Top.branch0.u and Top.branch1.u. Use PipelineConfig::to_mod_def"
)]
fn builtin_delay_rejects_a_separate_definition_with_matching_ports(#[case] imported: bool) {
    let model = PipelineConfig {
        depth: 2,
        ..Default::default()
    }
    .to_mod_def(8);
    let other = if imported {
        ModDef::from_verilog("br_delay_nr", DELAY_RTL)
            .unwrap()
            .parameterize(&[("Width", 8), ("NumStages", 2)])
    } else {
        let copy = model.stub("br_delay_nr");
        copy.set_usage(Usage::EmitNothingAndStop);
        copy
    };
    emit_leaves(&[&model, &other]);
}

#[test]
#[should_panic(expected = "Module br_delay_nr is frozen")]
fn builtin_delay_has_a_fixed_interface() {
    PipelineConfig::default()
        .to_mod_def(8)
        .add_port("extra", IO::Input(1));
}

#[test]
fn library_lookups_and_parameterizations_share_an_identity() {
    let source = "module Leaf #(parameter W=1, parameter MASK=0)(output [W-1:0] q); endmodule";
    let sources = [Source::text(source)];
    let library = VerilogLibrary::from_config(&ParserConfig {
        sources: &sources,
        ..Default::default()
    })
    .unwrap();
    let base = library.module("Leaf").unwrap();
    let byte = base.parameterize(&[("W", 8), ("MASK", 1)]);
    let wide = library.module("Leaf").unwrap().parameterize(&[("W", 16)]);
    let separate = library.modules().unwrap()[0].parameterize(&[("MASK", 1), ("W", 8)]);
    let sv = emit_leaves(&[&base, &byte, &wide, &separate]);
    assert_eq!(sv.matches("Leaf #(").count(), 3);
    ModDef::from_verilog("Top", format!("{source}\n{sv}")).unwrap();
}

#[test]
#[should_panic(
    expected = "Incompatible unparameterized references to Leaf at Top.branch1.u and Top.branch2.u"
)]
fn parser_overrides_cannot_hide_incompatible_unparameterized_views() {
    let sources = [Source::text(
        "module Leaf #(parameter W=1)(output [W-1:0] q); endmodule",
    )];
    let base = VerilogLibrary::from_config(&ParserConfig {
        sources: &sources,
        parameters: &[("W", "8")],
        ..Default::default()
    })
    .unwrap()
    .module("Leaf")
    .unwrap();
    // Both instances would emit without overrides, despite the different widths.
    let default = base.parameterize::<usize>(&[]);
    assert_eq!(base.get_port("q").io().width(), 8);
    assert_eq!(default.get_port("q").io().width(), 1);
    emit_leaves(&[&base.parameterize(&[("W", 4)]), &base, &default]);
}

#[rstest::rstest]
#[case::stub_first(true)]
#[case::stub_last(false)]
fn emitted_stub_binds_compatible_external_references(#[case] stub_first: bool) {
    let sources = [Source::text("module Leaf(output [7:0] q); endmodule")];
    let library = VerilogLibrary::from_config(&ParserConfig {
        sources: &sources,
        ..Default::default()
    })
    .unwrap();
    let external = library.module("Leaf").unwrap();
    let stub = library.module("Leaf").unwrap();
    let another_stub = library.modules().unwrap().remove(0);
    stub.set_usage(Usage::EmitStubAndStop);
    another_stub.set_usage(Usage::EmitStubAndStop);
    assert_eq!(external.get_usage(), Usage::EmitNothingAndStop);
    let leaves = if stub_first {
        [&stub, &external, &another_stub]
    } else {
        [&external, &stub, &another_stub]
    };
    let sv = emit_leaves(&leaves);
    assert_eq!(sv.matches("module Leaf").count(), 1);
    ModDef::from_verilog("Top", sv).unwrap();
}

#[test]
#[should_panic(expected = "Two distinct modules with the same name: Leaf")]
fn native_stub_does_not_supply_an_independent_import() {
    let external = ModDef::from_verilog("Leaf", "module Leaf(output [3:0] q); endmodule").unwrap();
    let stub = external.stub("Leaf");
    stub.set_usage(Usage::EmitStubAndStop);
    emit_leaves(&[&external, &stub]);
}

#[rstest::rstest]
#[should_panic(
    expected = "at Top.branch1.u overrides parameters on emitted stub Leaf at Top.branch0.u"
)]
#[case::stub_first(true)]
#[should_panic(
    expected = "at Top.branch0.u overrides parameters on emitted stub Leaf at Top.branch1.u"
)]
#[case::stub_last(false)]
fn external_reference_cannot_override_a_parameter_on_a_port_only_stub(#[case] stub_first: bool) {
    let base = ModDef::from_verilog(
        "Leaf",
        "module Leaf #(parameter MODE=0)(output q); endmodule",
    )
    .unwrap();
    let variant = base.parameterize(&[("MODE", 1)]);
    base.set_usage(Usage::EmitStubAndStop);
    if stub_first {
        emit_leaves(&[&base, &variant]);
    } else {
        emit_leaves(&[&variant, &base]);
    }
}

#[rstest::rstest]
#[case::root(true)]
#[case::nested(false)]
#[should_panic(expected = "overrides parameters on emitted stub Leaf")]
fn parameterized_stubs_are_rejected(#[case] root: bool) {
    let base = ModDef::from_verilog(
        "Leaf",
        "module Leaf #(parameter MODE=0)(output q); endmodule",
    )
    .unwrap();
    let stub = base.parameterize(&[("MODE", 1)]);
    stub.set_usage(Usage::EmitStubAndStop);
    if root {
        stub.emit(Default::default());
    } else {
        emit_leaves(&[&stub]);
    }
}

#[test]
#[should_panic(
    expected = "Cannot emit a full definition for Leaf at Top.branch0.u with parameter overrides"
)]
fn generated_definitions_cannot_accept_parameter_overrides() {
    let leaf = ModDef::from_verilog("Leaf", "module Leaf #(parameter W=1)(); endmodule")
        .unwrap()
        .parameterize(&[("W", 2)]);
    leaf.set_usage(Usage::EmitDefinitionAndDescend);
    emit_leaves(&[&leaf]);
}

#[test]
#[should_panic(expected = "at Top and Top.branch.u")]
fn root_definition_conflicts_with_nested_external_reference() {
    let external = ModDef::from_verilog("Top", "module Top(); endmodule").unwrap();
    let inner = external.wrap(Some("Inner"), Some("u"));
    inner
        .wrap(Some("Top"), Some("branch"))
        .emit(Default::default());
}

#[test]
fn external_boundaries_hide_internal_names() {
    let hidden = ModDef::new("Top");
    let leaf = hidden.wrap(Some("Leaf"), Some("hidden"));
    leaf.set_usage(Usage::EmitNothingAndStop);
    let sv = leaf.wrap(Some("Top"), Some("u")).emit(Default::default());
    assert_eq!(sv.matches("module Top;").count(), 1);
    assert!(!sv.contains("hidden"));
}

#[test]
fn test_emit_options_override_one_setting() {
    let options = EmitOptions {
        validate: false,
        bitblast_assignments: false,
        preserve_single_bit_slices: true,
        preserve_full_width_slices: true,
    };

    let bitblast_options = EmitOptions {
        bitblast_assignments: true,
        ..options
    };

    assert_eq!(
        bitblast_options,
        EmitOptions {
            validate: false,
            bitblast_assignments: true,
            preserve_single_bit_slices: true,
            preserve_full_width_slices: true,
        }
    );
    assert!(!options.bitblast_assignments);
}

#[test]
fn test_bitblast_assignments() {
    let mod_def = ModDef::new("BitblastAssignments");
    let y = mod_def.add_port("y", IO::Input(4));
    let x = mod_def.add_port("x", IO::Output(4));

    x.slice(3, 2).connect(&y.slice(1, 0));
    x.slice(1, 0).connect(&y.slice(3, 2));

    assert_eq!(
        mod_def.emit(EmitOptions {
            bitblast_assignments: true,
            ..Default::default()
        }),
        "\
module BitblastAssignments(
  input wire [3:0] y,
  output wire [3:0] x
);
  assign x[3] = y[1];
  assign x[2] = y[0];
  assign x[1] = y[3];
  assign x[0] = y[2];
endmodule
"
    );
}

#[test]
fn test_bitblast_assignment_constant_bit_order() {
    let mod_def = ModDef::new("BitblastConstant");
    mod_def.add_port("x", IO::Output(4)).tieoff(0b1001);

    assert_eq!(
        mod_def.emit(EmitOptions {
            bitblast_assignments: true,
            ..Default::default()
        }),
        "\
module BitblastConstant(
  output wire [3:0] x
);
  assign x[3] = 1'h1;
  assign x[2] = 1'h0;
  assign x[1] = 1'h0;
  assign x[0] = 1'h1;
endmodule
"
    );
}

#[test]
fn test_bitblast_assignment_constant_with_nonzero_lsb() {
    let mod_def = ModDef::new("BitblastSlicedConstant");
    let y = mod_def.add_port("y", IO::Input(2));
    let x = mod_def.add_port("x", IO::Output(4));

    x.slice(3, 2).tieoff(0b10);
    x.slice(1, 0).connect(&y);

    assert_eq!(
        mod_def.emit(EmitOptions {
            bitblast_assignments: true,
            ..Default::default()
        }),
        "\
module BitblastSlicedConstant(
  input wire [1:0] y,
  output wire [3:0] x
);
  assign x[3] = 1'h1;
  assign x[2] = 1'h0;
  assign x[1] = y[1];
  assign x[0] = y[0];
endmodule
"
    );
}

#[test]
fn test_bitblast_assignment_skips_unused_with_zero_and_nonzero_lsb() {
    let mod_def = ModDef::new("BitblastUnused");
    let unused_at_zero = mod_def.add_port("unused_at_zero", IO::Input(2));
    let partially_unused = mod_def.add_port("partially_unused", IO::Input(4));
    let x = mod_def.add_port("x", IO::Output(2));

    unused_at_zero.unused();
    partially_unused.slice(3, 2).unused();
    x.connect(&partially_unused.slice(1, 0));

    assert_eq!(
        mod_def.emit(EmitOptions {
            bitblast_assignments: true,
            ..Default::default()
        }),
        "\
module BitblastUnused(
  input wire [1:0] unused_at_zero,
  input wire [3:0] partially_unused,
  output wire [1:0] x
);
  assign x[1] = partially_unused[1];
  assign x[0] = partially_unused[0];
endmodule
"
    );
}

#[test]
fn test_bitblast_assignment_from_named_wire() {
    let source = ModDef::new("WireSource");
    source.set_usage(Usage::EmitStubAndStop);
    source.add_port("x", IO::Output(2));

    let mod_def = ModDef::new("BitblastWire");
    let y = mod_def.add_port("y", IO::Output(2));
    let source_inst = mod_def.instantiate(&source, Some("source"), None);
    let x = source_inst.get_port("x");

    x.connect(&y);
    x.specify_net_name("z");

    assert_eq!(
        mod_def.emit(EmitOptions {
            bitblast_assignments: true,
            ..Default::default()
        }),
        "\
module WireSource(
  output wire [1:0] x
);

endmodule
module BitblastWire(
  output wire [1:0] y
);
  wire [1:0] z;
  WireSource source (
    .x(z)
  );
  assign y[1] = z[1];
  assign y[0] = z[0];
endmodule
"
    );
}

#[test]
fn test_bitblast_assignment_from_named_wire_with_nonzero_lsb() {
    let source = ModDef::new("SlicedWireSource");
    source.set_usage(Usage::EmitStubAndStop);
    source.add_port("x", IO::Output(4));

    let mod_def = ModDef::new("BitblastSlicedWire");
    let y = mod_def.add_port("y", IO::Output(4));
    let source_inst = mod_def.instantiate(&source, Some("source"), None);
    let x = source_inst.get_port("x");

    x.slice(3, 2).connect(&y.slice(3, 2));
    x.slice(3, 2).specify_net_name("z");
    x.slice(1, 0).unused();
    y.slice(1, 0).tieoff(0);

    assert_eq!(
        mod_def.emit(EmitOptions {
            bitblast_assignments: true,
            ..Default::default()
        }),
        "\
module SlicedWireSource(
  output wire [3:0] x
);

endmodule
module BitblastSlicedWire(
  output wire [3:0] y
);
  wire [3:0] z;
  wire [3:0] source_x;
  SlicedWireSource source (
    .x({z[3:2], source_x[1:0]})
  );
  assign y[3] = z[3];
  assign y[2] = z[2];
  assign y[1] = 1'h0;
  assign y[0] = 1'h0;
endmodule
"
    );
}

#[test]
fn test_preserve_single_bit_slices() {
    let mod_def = ModDef::new("PreserveSingleBitSlices");
    let y = mod_def.add_port("y", IO::Input(4));
    let x = mod_def.add_port("x", IO::Output(4));

    x.slice(3, 1).connect(&y.slice(2, 0));
    x.bit(0).connect(&y.bit(3));

    assert_eq!(
        mod_def.emit(EmitOptions {
            preserve_single_bit_slices: true,
            ..Default::default()
        }),
        "\
module PreserveSingleBitSlices(
  input wire [3:0] y,
  output wire [3:0] x
);
  assign x[3:1] = y[2:0];
  assign x[0:0] = y[3:3];
endmodule
"
    );
}

#[test]
fn test_preserve_full_width_slices() {
    let mod_def = ModDef::new("PreserveFullWidthSlices");
    let y = mod_def.add_port("y", IO::Input(4));
    let x = mod_def.add_port("x", IO::Output(4));
    x.connect(&y);

    assert_eq!(
        mod_def.emit(EmitOptions {
            preserve_full_width_slices: true,
            ..Default::default()
        }),
        "\
module PreserveFullWidthSlices(
  input wire [3:0] y,
  output wire [3:0] x
);
  assign x[3:0] = y[3:0];
endmodule
"
    );
}

#[rstest::rstest]
#[case::module("module name", "module")]
#[case::port("port name", "with$dollar")]
#[case::escaped("port name", r"\plain")]
#[case::instance("instance name", "u.lane")]
#[case::parameter("parameter name", "WIDTH$bits")]
#[case::qualified_type("port type", "types$v1")]
fn emit_rejects_invalid_identifiers(#[case] role: &str, #[case] name: &str) {
    let top = ModDef::new(if role == "module name" { name } else { "Top" });
    match role {
        "module name" => {}
        "port name" => {
            top.add_port(name, IO::Output(1)).tieoff(0);
        }
        "instance name" => {
            top.instantiate(&ModDef::new("Leaf"), Some(name), None);
        }
        "parameter name" => {
            let rtl = format!("module Leaf #(parameter {name}=1) (); endmodule");
            let leaf = ModDef::from_verilog("Leaf", rtl).unwrap();
            top.instantiate(&leaf.parameterize(&[(name, 2)]), None, None);
        }
        "port type" => {
            let rtl = format!(
                "package {name}; typedef enum logic {{Idle, Busy}} mode_t; endpackage
                module Leaf(input {name}::mode_t mode); endmodule"
            );
            let leaf = ModDef::from_verilog("Leaf", rtl).unwrap();
            top.instantiate(&leaf, None, None)
                .get_port("mode")
                .tieoff(0);
        }
        _ => unreachable!(),
    }
    let error = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        top.emit(EmitOptions {
            validate: false,
            ..Default::default()
        })
    }))
    .unwrap_err();
    let message = error.downcast_ref::<String>().unwrap();
    assert!(
        message.contains(role) && message.contains(name),
        "{message}"
    );
}

#[test]
fn invalid_net_name_requests_leave_the_port_untouched() {
    let leaf = ModDef::new("Leaf");
    leaf.add_port("q", IO::Output(1)).tieoff(0);
    let top = ModDef::new("Top");
    let pin = top.instantiate(&leaf, None, None).get_port("q");
    pin.export_as("y");

    for name in ["", "9lane", "lane[0]", "always", r"\plain "] {
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pin.specify_net_name(name)))
                .is_err(),
            "{name:?}"
        );
    }
    pin.specify_net_name("lane");
    assert!(top.emit(Default::default()).contains("wire lane;"));
}

#[test]
fn escaped_names_inside_an_external_module_can_be_linked() {
    let rtl = r"module Leaf(input d, output q);
        wire \lane[0] ;
        buf \buffer[0] (\lane[0] , d);
        assign q = \lane[0] ;
    endmodule";
    let leaf = ModDef::from_verilog("Leaf", rtl).unwrap();
    let top = leaf.wrap(Some("Wrapper"), Some("u_leaf"));
    let wrapper = top.emit(Default::default());
    assert!(wrapper.contains("Leaf u_leaf"), "{wrapper}");
    ModDef::from_verilog("Wrapper", format!("{rtl}\n{wrapper}")).unwrap();
}

#[test]
#[should_panic(expected = "port name \"lane[0]\"")]
fn escaped_external_pin_fails_at_emission() {
    let leaf = ModDef::from_verilog("Leaf", r"module Leaf(output \lane[0] ); endmodule").unwrap();
    let top = ModDef::new("Top");
    top.instantiate(&leaf, None, None)
        .get_port("lane[0]")
        .unused();
    top.emit(Default::default());
}

#[test]
fn emits_ordinary_sv_names_top_and_clock() {
    let top = ModDef::new("top");
    top.add_port("clock", IO::Input(1)).unused();
    let rtl = top.emit(Default::default());
    let imported = ModDef::from_verilog("top", rtl).unwrap();
    assert!(imported.has_port("clock"));
}

#[cfg(feature = "block-ir")]
mod block_ir {
    use super::*;

    const IR: &str = include_str!("fixtures/block_ir/increment.block.ir");

    #[test]
    fn named_and_bulk_imports_from_one_library_share_a_binding() {
        let library = BlockIrLibrary::from_ir(IR).unwrap();
        let external = library.module("Increment").unwrap();
        let stub = library.modules().unwrap().remove(0);
        stub.set_usage(Usage::EmitStubAndStop);
        assert_eq!(external.get_usage(), Usage::EmitNothingAndStop);

        let sv = emit_leaves(&[&external, &stub]);
        assert_eq!(sv.matches("module Increment(").count(), 1);
        ModDef::from_verilog("Top", sv).unwrap();
    }

    #[test]
    #[should_panic(expected = "Two distinct modules with the same name: Increment")]
    fn independent_imports_conflict_even_with_identical_ir() {
        let first = ModDef::from_block_ir("Increment", IR).unwrap();
        let second = ModDef::from_block_ir("Increment", IR).unwrap();
        emit_leaves(&[&first, &second]);
    }

    #[test]
    #[should_panic(expected = "Two distinct modules with the same name: Increment")]
    fn matching_ports_do_not_unify_verilog_and_block_ir_imports() {
        let ir = ModDef::from_block_ir("Increment", IR).unwrap();
        let sv = ModDef::from_verilog("Increment", include_str!("fixtures/block_ir/increment.sv"))
            .unwrap();
        emit_leaves(&[&ir, &sv]);
    }
}
