// SPDX-License-Identifier: Apache-2.0

use num_bigint::BigInt;
use rstest::rstest;
use topstitch::*;

#[test]
fn test_tieoff() {
    // Define module A
    let a_mod_def = ModDef::new("A");
    a_mod_def.add_port("constant", IO::Output(8));
    a_mod_def.get_port("constant").tieoff(0x42);

    assert_eq!(
        a_mod_def.emit(EmitOptions::default()),
        "\
module A(
  output wire [7:0] constant
);
  assign constant = 8'h42;
endmodule
"
    );
}

#[test]
fn tieoff_enum_preserves_signed_bits_and_imported_input_cast() {
    let sink = ModDef::from_verilog(
        "Sink",
        "package p;
             typedef enum logic signed [139:0] { Negative = -140'sd2 } code_t;
         endpackage
         module Sink(input p::code_t code); endmodule",
    )
    .unwrap();
    let top = ModDef::new("Top");
    let code = top.instantiate(&sink, None, None).get_port("code");
    code.tieoff_enum("Negative");

    assert_eq!(
        code.get_connections()[0].other,
        ConnectedItem::Tieoff(Tieoff {
            value: (BigInt::from(1) << 140) - 2,
            width: 140,
        })
    );
    let rtl = top.emit(EmitOptions::default());
    assert!(rtl.contains(".code(p::code_t'(140'h"), "{rtl}");
}

#[test]
fn tieoff_enum_selects_native_array_elements_inside_a_struct() {
    let mode = PackedLayout::enumeration("Mode", 2, [("Idle", 0), ("Busy", 2)]);
    let header = PackedLayout::structure(
        "Header",
        [
            ("modes", PackedLayout::array_of(&mode, 2)),
            ("valid", PackedLayout::bits(1)),
        ],
    );
    let top = ModDef::new("Top");
    let out = top.add_port("header", header.output());
    out.field("modes").element(1).tieoff_enum("Busy");
    out.field("modes").element(0).tieoff_enum("Idle");
    out.field("valid").tieoff(1);

    let rtl = top.emit(EmitOptions::default());
    assert!(rtl.contains("assign header = 5'h11;"), "{rtl}");
}

#[test]
#[should_panic(expected = "No enum member Busy in mode")]
fn tieoff_enum_rejects_missing_member() {
    let mode = PackedLayout::enumeration("Mode", 2, [("Idle", 0)]);
    let top = ModDef::new("Top");
    top.add_port("mode", mode.output()).tieoff_enum("Busy");
}

#[rstest]
#[case(1)]
#[case(2)]
#[should_panic(expected = "must be a single enum")]
fn tieoff_enum_requires_an_array_index_even_for_one_element(#[case] count: usize) {
    let mode = PackedLayout::enumeration("Mode", 2, [("Idle", 0)]);
    let modes = PackedLayout::array_of(&mode, count);
    let top = ModDef::new("Top");
    top.add_port("modes", modes.output()).tieoff_enum("Idle");
}

#[rstest]
#[case(1, 0)]
#[case(0, 1)]
#[should_panic(expected = "contains X or Z bits")]
fn tieoff_enum_rejects_unknown_bits(#[case] x: u8, #[case] z: u8) {
    let value = EnumValue::from_bits(2, false, 2u8.into(), x.into(), z.into());
    let mode = PackedLayout::from_enum_values("Mode", [("Unknown", value)]);
    let top = ModDef::new("Top");
    top.add_port("mode", mode.output()).tieoff_enum("Unknown");
}

#[test]
fn test_tieoff_mod_inst() {
    // Define module A
    let a_mod_def = ModDef::new("A");
    a_mod_def.add_port("a0", IO::Input(8)).unused();
    a_mod_def.add_port("a1", IO::Input(8)).unused();
    a_mod_def.add_port("a2", IO::Input(8)).unused();
    let b_mod_def = ModDef::new("B");
    b_mod_def.add_port("b0", IO::Output(8)).tieoff(0x12);
    let a_inst = b_mod_def.instantiate(&a_mod_def, Some("a_inst"), None);
    a_inst.get_port("a0").tieoff(0x23);
    a_inst.get_port("a1").slice(3, 0).tieoff(0x3);
    a_inst.get_port("a1").slice(7, 4).tieoff(0x4);
    a_inst.get_port("a2").slice(7, 4).tieoff(0x5);
    a_inst.get_port("a2").slice(3, 0).export_as("b1");

    assert_eq!(
        b_mod_def.emit(EmitOptions::default()),
        "\
module A(
  input wire [7:0] a0,
  input wire [7:0] a1,
  input wire [7:0] a2
);

endmodule
module B(
  output wire [7:0] b0,
  input wire [3:0] b1
);
  A a_inst (
    .a0(8'h23),
    .a1(8'h43),
    .a2({4'h5, b1})
  );
  assign b0 = 8'h12;
endmodule
"
    );
}

#[test]
fn test_tieoff_modinst_input() {
    let leaf = ModDef::new("LeafMod");
    leaf.set_usage(Usage::EmitStubAndStop);
    leaf.add_port("in", IO::Input(1));

    let parent = ModDef::new("ParentMod");
    let inst = parent.instantiate(&leaf, Some("leaf_inst"), None);

    inst.get_port("in").tieoff(0);

    parent.emit(EmitOptions::default()); // Should pass
}

#[test]
fn test_tieoff_moddef_output() {
    let mod_def = ModDef::new("TestMod");
    let out_port = mod_def.add_port("out", IO::Output(1));

    out_port.tieoff(1);

    mod_def.emit(EmitOptions::default()); // Should pass
}

#[test]
#[should_panic(expected = "TestMod.in[0:0] has the wrong directionality to be tied off")]
fn test_invalid_tieoff_moddef_input() {
    let mod_def = ModDef::new("TestMod");
    let in_port = mod_def.add_port("in", IO::Input(1));

    in_port.tieoff(0);

    mod_def.emit(EmitOptions::default()); // Should panic
}

#[test]
#[should_panic(
    expected = "ParentMod.leaf_inst.out[0:0] has the wrong directionality to be tied off"
)]
fn test_invalid_tieoff_modinst_output() {
    let leaf = ModDef::new("LeafMod");
    leaf.set_usage(Usage::EmitStubAndStop);
    leaf.add_port("out", IO::Output(1));

    let parent = ModDef::new("ParentMod");
    let inst = parent.instantiate(&leaf, Some("leaf_inst"), None);

    inst.get_port("out").tieoff(0);

    parent.emit(EmitOptions::default()); // Should panic
}

#[test]
fn test_interface_tieoff_and_unused() {
    let module_a_verilog = "
    module ModuleA (
        input [31:0] a_data,
        input a_valid,
        output a_ready
    );
    endmodule
    ";

    let module_a = ModDef::from_verilog("ModuleA", module_a_verilog).unwrap();
    module_a.def_intf_from_prefix("a_intf", "a_");

    let top_module = ModDef::new("TopModule");
    top_module.add_port("top_data", IO::Output(32));
    top_module.add_port("top_valid", IO::Output(1));
    top_module.add_port("top_ready", IO::Input(1));
    let top_intf = top_module.def_intf_from_prefix("top_intf", "top_");

    let a_inst = top_module.instantiate(&module_a, Some("inst_a"), None);

    let a_intf = a_inst.get_intf("a_intf");

    a_intf.tieoff(0);
    a_intf.unused();

    top_intf.tieoff(0);
    top_intf.unused();

    assert_eq!(
        top_module.emit(EmitOptions::default()),
        "\
module TopModule(
  output wire [31:0] top_data,
  output wire top_valid,
  input wire top_ready
);
  ModuleA inst_a (
    .a_data(32'h0000_0000),
    .a_valid(1'h0),
    .a_ready()
  );
  assign top_data = 32'h0000_0000;
  assign top_valid = 1'h0;
endmodule
"
    );
}
