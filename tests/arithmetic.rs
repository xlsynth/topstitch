// SPDX-License-Identifier: Apache-2.0

use std::fmt::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use topstitch::{
    EmitOptions, IO, LogicPort, ModDef, ParserConfig, Port, Source, VerilogLibrary, bits,
};

#[test]
fn arithmetic_preserves_width_signedness_and_unknown_bits() {
    let top = ModDef::new("Arithmetic");
    let a = top.add_port("a", IO::Input(5));
    let b = top.add_port("b", IO::Input(5));
    let n = top.add_port("n", IO::Input(3));
    // The three input vectors are (-5, 3, 1), (MIN, -1, 7), and (z0010, 0, X).
    let outputs = [
        (
            "wide_sum",
            (&a + &b).zero_extend(9),
            ["9'd30", "9'd15", "9'b0000xxxxx"],
        ),
        (
            "wide_product",
            (&a * &b).sign_extend(9),
            ["9'd497", "9'd496", "'x"],
        ),
        (
            "wide_neg",
            (-&a).zero_extend(9),
            ["9'd5", "9'd16", "9'b0000xxxxx"],
        ),
        ("quotient", a.sdiv(&b), ["5'd31", "5'd16", "'x"]),
        ("remainder", a.srem(&b), ["5'd30", "5'd0", "'x"]),
        ("unsigned_quotient", &a / &b, ["5'd9", "5'd0", "'x"]),
        ("unsigned_remainder", &a % &b, ["5'd0", "5'd16", "'x"]),
        ("signed_lit", a.sgt(-6), ["'1", "'0", "'x"]),
        ("signed_pair", a.sdiv(&b).gt(b.ashr(&n)), ["'1", "'0", "'x"]),
        (
            "unsigned_pair",
            a.sign_extend(8).lt(b.sign_extend(8)),
            ["'0", "'1", "'x"],
        ),
        ("power", a.pow(&n), ["5'd27", "5'd0", "'x"]),
        ("shifted", bits(5, 1) << &n, ["5'd2", "5'd0", "'x"]),
        ("sign_shift", a.ashr(&n), ["5'd29", "5'd31", "'x"]),
        ("zero_shift", &a >> &n, ["5'd13", "5'd0", "'x"]),
        ("difference", 1u8 - &a, ["5'd6", "5'd17", "'x"]),
        ("logic_equal", a.equals(&b), ["'0", "'0", "'0"]),
        (
            "extended",
            a.sign_extend(9),
            ["9'd507", "9'd496", "9'bzzzzz0010"],
        ),
    ];
    for (name, value, _) in &outputs {
        top.add_port(name, IO::Output(value.io().width()))
            .connect(value);
    }
    for bitblast_assignments in [false, true] {
        let sv = top.emit(EmitOptions {
            bitblast_assignments,
            ..Default::default()
        });
        ModDef::from_verilog("Arithmetic", &sv).unwrap();
        let mut source = String::from("package arithmetic_test;\ntypedef struct packed {\n");
        for (name, value, _) in &outputs {
            writeln!(source, "logic [{}:0] {name};", value.io().width() - 1).unwrap();
        }
        source.push_str("} results_t;\nfunction automatic results_t evaluate(input logic [4:0] a, b, input logic [2:0] n);\n");
        // Replay the emitted continuous assignments inside a constant function for Slang to evaluate.
        for (name, value, _) in &outputs {
            writeln!(source, "logic [{}:0] {name};", value.io().width() - 1).unwrap();
        }
        for decl in sv.lines().filter_map(|l| l.trim().strip_prefix("wire ")) {
            writeln!(source, "logic {decl}").unwrap();
        }
        for assign in sv.lines().filter_map(|l| l.trim().strip_prefix("assign ")) {
            writeln!(source, "{assign}").unwrap();
        }
        let names = outputs.iter().map(|(name, _, _)| *name).collect::<Vec<_>>();
        writeln!(source, "return {{{}}}; endfunction", names.join(", ")).unwrap();
        for (i, args) in ["27, 3, 1", "16, 31, 7", "5'bz0010, 0, 3'bx"]
            .iter()
            .enumerate()
        {
            writeln!(source, "localparam results_t got_{i} = evaluate({args});").unwrap();
            for (name, _, expected) in &outputs {
                writeln!(
                    source,
                    "localparam ok_{name}_{i} = got_{i}.{name} === {};",
                    expected[i]
                )
                .unwrap();
            }
        }
        source.push_str("endpackage");
        let sources = [Source::text(source)];
        let lib = VerilogLibrary::from_config(&ParserConfig {
            sources: &sources,
            ..Default::default()
        })
        .unwrap();
        let pkg = &lib.packages().unwrap()["arithmetic_test"];
        for (name, _, expected) in &outputs {
            for i in 0..expected.len() {
                assert_eq!(
                    u32::try_from(&pkg[format!("ok_{name}_{i}").as_str()]).unwrap(),
                    1,
                    "{name} on input vector {i} with bitblast={bitblast_assignments}:\n{sv}"
                );
            }
        }
    }
}

#[test]
fn invalid_operands_fail_before_instantiation() {
    let top = ModDef::new("Inputs");
    let a = top.add_port("a", IO::Input(4));
    let reject = |make: &dyn Fn() -> Port| {
        assert!(catch_unwind(AssertUnwindSafe(make)).is_err());
        assert!(top.get_instances().is_empty());
        assert!(a.get_connections().is_empty());
    };
    reject(&|| &a + a.bit(0));
    reject(&|| a.equals(16));
    reject(&|| a.sdiv(-9));
    reject(&|| a.ashr(-1));
    reject(&|| a.pow(-1));
    reject(&|| a.sign_extend(3));
}
