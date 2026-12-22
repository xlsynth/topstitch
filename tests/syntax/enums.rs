// SPDX-License-Identifier: Apache-2.0

use super::module_from_config;

use topstitch::*;

#[test]
fn test_enum_type_remap() {
    let input_verilog = "
        package color_pkg;
            typedef enum bit[1:0] {RED, GREEN, BLUE} rgb_t;
        endpackage
        module ModA import color_pkg::*; (
            input rgb_t portA,
            output rgb_t portB,
            input rgb_t [3:0] portC,
            output rgb_t [3:0] portD
        );
        endmodule
        ";

    let mod_a = ModDef::from_verilog("ModA", input_verilog).unwrap();
    let wrapped = mod_a.wrap(None, None);

    assert_eq!(
        wrapped.emit(EmitOptions::default()),
        "\
module ModA_wrapper(
  input wire [1:0] portA,
  output wire [1:0] portB,
  input wire [7:0] portC,
  output wire [7:0] portD
);
  ModA ModA_i (
    .portA(color_pkg::rgb_t'(portA)),
    .portB(portB),
    .portC(portC),
    .portD(portD)
  );
endmodule
"
    );
}

#[test]
fn test_enum_type_remap_parameterized() {
    let input_verilog = "
        package color_pkg;
            typedef enum bit[1:0] {RED, GREEN, BLUE} rgb_t;
        endpackage
        module ModA import color_pkg::*; #(
            parameter MY_PARAM = 8
        ) (
            input rgb_t portA,
            output rgb_t portB,
            input rgb_t [3:0] portC,
            output rgb_t [3:0] portD,
            input [MY_PARAM-1:0] portE
        );
        endmodule
        ";

    let mod_a = ModDef::from_verilog("ModA", input_verilog).unwrap();
    let mod_a_parameterized = mod_a.parameterize(&[("MY_PARAM", 16)]);
    let wrapped = mod_a_parameterized.wrap(None, None);

    assert_eq!(
        wrapped.emit(EmitOptions::default()),
        "\
module ModA_wrapper(
  input wire [1:0] portA,
  output wire [1:0] portB,
  input wire [7:0] portC,
  output wire [7:0] portD,
  input wire [15:0] portE
);
  ModA #(
    .MY_PARAM(32'h0000_0010)
  ) ModA_i (
    .portA(color_pkg::rgb_t'(portA)),
    .portB(portB),
    .portC(portC),
    .portD(portD),
    .portE(portE)
  );
endmodule
"
    );
}

#[test]
fn test_enum_relaxed() {
    let input_verilog = "
        typedef enum logic [1:0] {
            A=0,
            B=1,
            C=2
        } enum_t;

        module foo (
            output enum_t a,
            input logic [1:0] b
        );
            assign a = b;
        endmodule
        ";

    let config = ParserConfig {
        sources: &[Source::text(input_verilog)],
        relax_enum_conversions: true,
        ..Default::default()
    };

    let foo = module_from_config("foo", &config);

    assert_eq!(foo.get_ports(None).len(), 2);
    assert_eq!(foo.get_port("a").io().width(), 2);
    assert_eq!(foo.get_port("b").io().width(), 2);
}

#[test]
fn test_enum_no_package() {
    let input_verilog = "
        typedef enum bit[1:0] {RED, GREEN, BLUE} rgb_t;
        module a (
            input rgb_t x
        );
        endmodule
        ";

    let mod_a = ModDef::from_verilog("a", input_verilog).unwrap();
    let wrapped = mod_a.wrap(Some("top"), Some("a_inst"));

    assert_eq!(
        wrapped.emit(EmitOptions::default()),
        "\
module top(
  input wire [1:0] x
);
  a a_inst (
    .x(rgb_t'(x))
  );
endmodule
"
    );
}

#[test]
fn autoconnect_casts_only_at_the_declared_enum_input() {
    let source = "
        typedef enum logic [1:0] { Idle, Run } mode_t;
        module Sink(input mode_t mode); endmodule
    ";
    let sink = ModDef::from_verilog("Sink", source).unwrap();
    let adapter = ModDef::new("Adapter");
    let inst = adapter.instantiate(&sink, None, Some(&["mode"]));
    for port in [inst.get_port("mode"), adapter.get_port("mode")] {
        let view = port.packed_view().unwrap();
        assert_eq!(u8::try_from(&view.enum_members().unwrap()["Run"]), Ok(1));
    }

    let top = adapter.wrap(Some("Top"), None);
    let rtl = top.emit(EmitOptions::default());
    assert!(rtl.contains(".mode(mode_t'(mode))"), "{rtl}");
    assert!(rtl.contains(".mode(mode)"), "{rtl}");
}

#[test]
fn stub_and_original_use_the_same_enum_input_cast() {
    let sink = ModDef::from_verilog(
        "Sink",
        "
        package p; typedef enum logic [1:0] { Idle, Run } mode_t; endpackage
        module Sink(input p::mode_t mode); endmodule
    ",
    )
    .unwrap();
    let stub = sink.stub("SinkStub");
    stub.set_usage(Usage::EmitStubAndStop);
    let top = ModDef::new("Top");
    let input = sink.get_port("mode").copy_to(&top);
    for def in [&sink, &stub] {
        top.instantiate(def, None, None)
            .get_port("mode")
            .connect(&input);
    }
    let rtl = top.emit(EmitOptions::default());
    assert_eq!(rtl.matches(".mode(p::mode_t'(mode))").count(), 2, "{rtl}");
    let wrapper = top.wrap(None, None).emit(EmitOptions::default());
    assert!(wrapper.contains(".mode(mode)"), "{wrapper}");
}

const MODE_SINK: &str = "
    typedef enum logic { Idle, Run } mode_t;
    module Sink(input mode_t mode); endmodule
";

#[rstest::rstest]
#[case::unqualified(MODE_SINK, "mode_t", "mode_t__1")]
#[case::qualified(
    "package p; typedef enum logic { Idle, Run } mode_t; endpackage
     module Sink(input p::mode_t mode); endmodule",
    "p::mode_t",
    "mode_t"
)]
fn generated_wire_respects_enum_cast_scope(
    #[case] rtl: &str,
    #[case] ty: &str,
    #[case] wire: &str,
) {
    let source = ModDef::new("Source");
    source.add_port("t", IO::Output(1)).tieoff(0);
    let sink = ModDef::from_verilog("Sink", rtl).unwrap();
    let top = ModDef::new("Top");
    let output = top.instantiate(&source, Some("mode"), None).get_port("t");
    for name in ["left", "right"] {
        top.instantiate(&sink, Some(name), None)
            .get_port("mode")
            .connect(&output);
    }

    let sv = top.emit(EmitOptions::default());
    assert!(sv.contains(&format!(".t({wire})")), "{sv}");
    let cast = format!(".mode({ty}'({wire}))");
    assert_eq!(sv.matches(&cast).count(), 2, "{sv}");
    super::strict_module_from_text("Top", format!("{rtl}\n{sv}"));
}

#[rstest::rstest]
#[should_panic(expected = "unqualified enum type mode_t")]
fn fixed_names_cannot_shadow_enum_casts(
    #[values("port", "instance", "wire")] kind: &str,
    #[values(false, true)] sink_first: bool,
) {
    let sink = ModDef::from_verilog("Sink", MODE_SINK).unwrap();
    let top = ModDef::new("Top");
    let add_sink = || {
        top.instantiate(&sink, None, None)
            .get_port("mode")
            .tieoff(0)
    };
    if sink_first {
        add_sink();
    }
    match kind {
        "port" => top.add_port("mode_t", IO::Input(1)).unused(),
        "instance" => {
            top.instantiate(&ModDef::new("Leaf"), Some("mode_t"), None);
        }
        "wire" => {
            let source = ModDef::new("Source");
            source.add_port("q", IO::Output(1)).tieoff(0);
            let q = top.instantiate(&source, None, None).get_port("q");
            q.export_as("out");
            q.specify_net_name("mode_t");
        }
        _ => unreachable!(),
    }
    if !sink_first {
        add_sink();
    }
    top.emit(EmitOptions::default());
}
