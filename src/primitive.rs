// SPDX-License-Identifier: Apache-2.0

//! Built-in logic represented by ordinary module instances and port connections.

mod input;
mod mapping;
pub(crate) mod tree;
pub use input::{LogicInput, bits, hex};
pub use mapping::{FlopByWidthFactory, FlopFlavor, FlopPins, GateMap, Mux2Pins, PrimitivePolicy};

use indexmap::IndexSet;
use std::collections::HashMap;
use std::ops::{Add, BitAnd, BitOr, BitXor, Div, Mul, Neg, Not, Rem, Shl, Shr, Sub};
use std::sync::Arc;

use num_bigint::{BigInt, BigUint};

use crate::port::PortDirectionality;
use crate::{
    Clock, ClockPin, ClockRole, ConnectedItem, ConvertibleToPortSlice, IO, ModDef, ModInst, Port,
    PortSlice, Tieoff,
};

/// Optional output packing the input and each registered stage, from LSB to MSB.
pub(crate) const DELAY_STAGES_PORT: &str = "out_stages";

/// Operation performed by a built-in module. Arithmetic wraps at the data width.
/// Reductions and comparisons produce one bit. Shift counts and exponents are unsigned.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub enum Primitive {
    And,
    Or,
    Xor,
    Not,
    Add,
    Sub,
    Neg,
    Mul,
    Div,
    Rem,
    SDiv,
    SRem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    SLt,
    SLe,
    SGt,
    SGe,
    Shl {
        amount_width: usize,
    },
    Shr {
        amount_width: usize,
    },
    AShr {
        amount_width: usize,
    },
    Pow {
        exponent_width: usize,
    },
    /// Wire a narrower input into the low bits and tie the upper bits to zero.
    ZeroExtend {
        input_width: usize,
    },
    /// Wire a narrower input into the low bits and replicate its top bit above it.
    SignExtend {
        input_width: usize,
    },
    ReduceAnd,
    ReduceOr,
    ReduceXor,
    /// Pure wiring in SV order, most significant part first.
    Concat {
        widths: Vec<usize>,
    },
    /// Advances a word by the given number of active clock edges. Zero cycles is wiring.
    Delay {
        cycles: usize,
        falling: bool,
        reset: Option<(ResetKind, BigUint)>,
    },
    /// Inputs are `sel`, `d0`, `d1`, ... and optionally `fallback`. Output is `y`.
    Select {
        index_width: usize,
        arms: usize,
        fallback: bool,
    },
    /// Inputs are `d`, `clk` and optionally `rst`. Output is `q`.
    Flop {
        falling: bool,
        reset: Option<(ResetKind, BigUint)>,
    },
}

/// Timing and polarity of a flop reset.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum ResetKind {
    SyncHigh,
    SyncLow,
    AsyncHigh,
    AsyncLow,
}

#[derive(Default)]
pub(crate) struct PrimitiveInstances {
    pub(crate) mapped_body: bool,
    pub(crate) policy: PrimitivePolicy,
    pub(crate) policy_epoch: usize,
    pub(crate) instantiated_logic: bool,
    mapped_definitions: HashMap<(Primitive, usize), ModDef>,
    definitions: HashMap<(Primitive, usize), ModDef>,
    pub(crate) anonymous: IndexSet<String>,
}

impl ModDef {
    /// Returns the built-in definition used by operator sugar in this parent.
    /// Bitwise and arithmetic operations have input `a`, optional input `b`, and output `y`.
    /// `width` is the operand width for comparisons and reductions, and the output width otherwise.
    /// Its internal wiring is fixed. Connect pins on the instantiated primitive, or use
    /// [`ModDef::wrap`] to add surrounding logic in a new definition.
    pub fn primitive_def(&self, kind: Primitive, width: usize) -> ModDef {
        assert!(width > 0, "primitive data width must be positive");
        let mut core = self.core.write();
        core.primitives
            .definitions
            .entry((kind.clone(), width))
            .or_insert_with(|| {
                let def = ModDef::new(kind.definition_name(width));
                for (name, io) in kind.ports(width) {
                    def.add_port(name, io);
                }
                kind.annotate_clock_ports(&def);
                // Give pure wiring a structural path for bit-level connection tracing.
                match &kind {
                    Primitive::Concat { widths } => {
                        let y = def.get_port("y");
                        let mut offset = 0;
                        for (i, part) in widths.iter().enumerate().rev() {
                            y.slice(offset + part - 1, offset)
                                .connect(&def.get_port(format!("d{i}")));
                            offset += part;
                        }
                    }
                    Primitive::ZeroExtend { input_width }
                    | Primitive::SignExtend { input_width } => {
                        let a = def.get_port("a");
                        let y = def.get_port("y");
                        y.slice(input_width - 1, 0).connect(&a);
                        if width > *input_width {
                            if matches!(kind, Primitive::ZeroExtend { .. }) {
                                y.slice(width - 1, *input_width).tieoff(0);
                            } else {
                                let sign = a.bit(input_width - 1);
                                for bit in *input_width..width {
                                    y.bit(bit).connect(&sign);
                                }
                            }
                        }
                    }
                    Primitive::Delay { cycles: 0, .. } => {
                        let input = def.get_port("in");
                        def.get_port("out").connect(&input);
                        def.get_port(DELAY_STAGES_PORT).connect(&input);
                    }
                    _ => {}
                }
                def.core.write().primitive = Some(kind);
                def
            })
            .clone()
    }

    /// Returns this definition's built-in operation, if any, for hierarchy and path queries.
    pub fn primitive_kind(&self) -> Option<Primitive> {
        self.core.read().primitive.clone()
    }
}

/// Concatenates nonempty, same-scope ports or slices into one bus, most significant first.
/// A single part covering an entire port returns the original port and preserves its direction.
/// A partial port or multiple parts produce an output that reads the concatenated values.
/// To carry drives both ways between inout slices, connect the corresponding slices directly.
/// Pure wiring in all policies, including `Forbid`. No clock or cell mapping is needed.
pub fn concat<T: ConvertibleToPortSlice>(parts: impl IntoIterator<Item = T>) -> Port {
    let parts: Vec<_> = parts.into_iter().map(|p| p.to_port_slice()).collect();
    let widths: Vec<_> = parts.iter().map(PortSlice::width).collect();
    let width = widths
        .iter()
        .try_fold(0usize, |sum, w| sum.checked_add(*w))
        .expect("concat width overflow");
    assert!(
        width > 0 && !widths.contains(&0),
        "concat needs nonempty parts"
    );
    if let [p] = parts.as_slice()
        && p.width() == p.port.io().width()
    {
        assert!(
            p.get_directionality()
                .compatible_with(&PortDirectionality::Receiver),
            "concat needs a source"
        );
        return p.port.clone();
    }
    let inputs = parts
        .into_iter()
        .enumerate()
        .map(|(i, p)| (format!("d{i}"), p.into()))
        .collect();
    build(Primitive::Concat { widths }, width, inputs)
}

/// Operations on existing ports and slices. Each result is the output port of a primitive.
/// Data operands and resets can read the resolved value of an inout port.
///
/// Arithmetic evaluates at the common operand width. Extend both inputs before an
/// operation to keep additional bits. Counts and exponents have independent widths.
/// Signed comparisons, division, and remainder interpret both operands as two's
/// complement and also accept negative integers that fit. Results are unsigned ports.
///
/// ```
/// use topstitch::{IO, LogicPort, ModDef};
/// let top = ModDef::new("Average");
/// let a = top.add_port("a", IO::Input(8));
/// let b = top.add_port("b", IO::Input(8));
/// let sum = a.zero_extend(9) + b.zero_extend(9);
/// let avg = &sum >> 1;
/// top.add_port("avg", IO::Output(8)).connect(&avg.slice(7, 0));
/// avg.bit(8).unused();
/// ```
///
/// A literal on the left of a shift needs its own data width, e.g. `bits(8, 1) << &amount`.
///
/// ```compile_fail
/// use topstitch::Port;
/// fn shift(amount: &Port) -> Port { 1u8 << amount }
/// ```
pub trait LogicPort: ConvertibleToPortSlice {
    /// Reduces all bits to one bit with SystemVerilog unary AND (`&x`).
    fn and(&self) -> Port {
        unary(Primitive::ReduceAnd, self.to_port_slice())
    }

    /// Reduces all bits to one bit with SystemVerilog unary OR (`|x`).
    fn or(&self) -> Port {
        unary(Primitive::ReduceOr, self.to_port_slice())
    }

    /// Computes odd parity with SystemVerilog unary XOR (`^x`).
    fn xor(&self) -> Port {
        unary(Primitive::ReduceXor, self.to_port_slice())
    }

    /// Compares equal-width bit patterns with SystemVerilog `==`, returning a one-bit signal.
    fn equals(&self, rhs: impl Into<LogicInput>) -> Port {
        binary(Primitive::Eq, self.to_port_slice().into(), rhs.into())
    }

    /// Compares equal-width bit patterns with SystemVerilog `!=`, returning a one-bit signal.
    fn not_equals(&self, rhs: impl Into<LogicInput>) -> Port {
        binary(Primitive::Ne, self.to_port_slice().into(), rhs.into())
    }

    /// Unsigned less than, returning a one-bit signal.
    fn lt(&self, rhs: impl Into<LogicInput>) -> Port {
        binary(Primitive::Lt, self.to_port_slice().into(), rhs.into())
    }

    /// Unsigned less than or equal, returning a one-bit signal.
    fn le(&self, rhs: impl Into<LogicInput>) -> Port {
        binary(Primitive::Le, self.to_port_slice().into(), rhs.into())
    }

    /// Unsigned greater than, returning a one-bit signal.
    fn gt(&self, rhs: impl Into<LogicInput>) -> Port {
        binary(Primitive::Gt, self.to_port_slice().into(), rhs.into())
    }

    /// Unsigned greater than or equal, returning a one-bit signal.
    fn ge(&self, rhs: impl Into<LogicInput>) -> Port {
        binary(Primitive::Ge, self.to_port_slice().into(), rhs.into())
    }

    /// Signed less than, interpreting both words as two's complement.
    fn slt(&self, rhs: impl Into<LogicInput>) -> Port {
        signed_binary(Primitive::SLt, self.to_port_slice(), rhs.into())
    }

    /// Signed less than or equal, interpreting both words as two's complement.
    fn sle(&self, rhs: impl Into<LogicInput>) -> Port {
        signed_binary(Primitive::SLe, self.to_port_slice(), rhs.into())
    }

    /// Signed greater than, interpreting both words as two's complement.
    fn sgt(&self, rhs: impl Into<LogicInput>) -> Port {
        signed_binary(Primitive::SGt, self.to_port_slice(), rhs.into())
    }

    /// Signed greater than or equal, interpreting both words as two's complement.
    fn sge(&self, rhs: impl Into<LogicInput>) -> Port {
        signed_binary(Primitive::SGe, self.to_port_slice(), rhs.into())
    }

    /// Two's complement division, truncated toward zero at the operand width.
    fn sdiv(&self, rhs: impl Into<LogicInput>) -> Port {
        signed_binary(Primitive::SDiv, self.to_port_slice(), rhs.into())
    }

    /// Two's complement remainder at the operand width, with the sign of the dividend.
    fn srem(&self, rhs: impl Into<LogicInput>) -> Port {
        signed_binary(Primitive::SRem, self.to_port_slice(), rhs.into())
    }

    /// Shifts right, copying the sign bit into vacated bits. The unsigned amount has its own width.
    fn ashr(&self, amount: impl Into<LogicInput>) -> Port {
        independent_rhs(
            |amount_width| Primitive::AShr { amount_width },
            self.to_port_slice().into(),
            amount.into(),
        )
    }

    /// Raises this word to an unsigned exponent, keeping the low bits at the base width.
    fn pow(&self, exponent: impl Into<LogicInput>) -> Port {
        independent_rhs(
            |exponent_width| Primitive::Pow { exponent_width },
            self.to_port_slice().into(),
            exponent.into(),
        )
    }

    /// Widens to `width` bits with leading zeros. Pure wiring under every policy.
    /// At equal width this follows the single-part [`concat()`] rule. Panics if narrowing.
    fn zero_extend(&self, width: usize) -> Port {
        let a = self.to_port_slice();
        let input_width = a.width();
        if width == input_width {
            return concat([a]);
        }
        build(
            Primitive::ZeroExtend { input_width },
            width,
            vec![("a".into(), a.into())],
        )
    }

    /// Widens to `width` bits by repeating the top bit. Pure wiring under every policy.
    /// At equal width this follows the single-part [`concat()`] rule. Panics if narrowing.
    fn sign_extend(&self, width: usize) -> Port {
        let a = self.to_port_slice();
        let input_width = a.width();
        if width == input_width {
            return concat([a]);
        }
        build(
            Primitive::SignExtend { input_width },
            width,
            vec![("a".into(), a.into())],
        )
    }

    /// Selects `when_true` when this one-bit signal is high. Either data arm may be a literal.
    /// At least one arm must supply a width, e.g. `sel.select(bits(8, 3), 0)`.
    fn select(&self, when_true: impl Into<LogicInput>, when_false: impl Into<LogicInput>) -> Port {
        let sel = self.to_port_slice();
        assert_eq!(sel.width(), 1, "select requires a one-bit selector");
        indexed_select(sel, [when_false.into(), when_true.into()], None)
    }

    /// Selects by unsigned index in iterator order. Requires exactly `2^index_width` arms.
    /// For a multi-bit index containing X or Z, the behavioral case returns zero.
    /// A complete one-bit table uses a ternary. Mapped tables use library mux cells.
    /// Signals and explicitly sized literals supply the width of all integer arms.
    fn select_from<T: Into<LogicInput>>(&self, arms: impl IntoIterator<Item = T>) -> Port {
        indexed_select(self.to_port_slice(), arms, None)
    }

    /// Selects by unsigned index, using `fallback` for every omitted index.
    /// In behavioral RTL the case default also handles X and Z indices.
    /// A mapped mux tree follows the cells' behavior for unknown select bits.
    /// A signal or explicitly sized fallback can supply the width of the table.
    fn select_from_or<T: Into<LogicInput>>(
        &self,
        arms: impl IntoIterator<Item = T>,
        fallback: impl Into<LogicInput>,
    ) -> Port {
        indexed_select(self.to_port_slice(), arms, Some(fallback.into()))
    }

    /// Registers on the rising edge of the physical clock shared by all selected data bits.
    /// Unannotated instance outputs, including expressions, use the containing module's default.
    /// Use [`flop_with`](Self::flop_with) to select an explicit clock when there is no unique source.
    fn flop(&self) -> Port {
        register(self.to_port_slice(), FlopOptions::default(), None)
    }

    /// Registers on an explicit clock edge, with a reset, or with a (clock, reset) pair.
    /// A reset alone uses the same clock as [`flop`](Self::flop).
    fn flop_with(&self, options: impl Into<FlopOptions>) -> Port {
        register(self.to_port_slice(), options.into(), None)
    }

    /// Delays this word by N rising edges of the clock selected by [`flop`](Self::flop).
    /// At zero cycles, [`concat()`] returns the original whole port or an output reading a partial slice.
    /// An inout retains its bidirectional connection when the operand covers the whole port.
    fn delay(&self, cycles: usize) -> Port {
        self.delay_with(cycles, FlopOptions::default())
    }

    /// Delays on an explicit clock/reset configuration. Reset applies to every stage.
    /// A reset alone uses the same clock as [`flop`](Self::flop).
    /// At zero cycles the result is the same wiring as [`delay(0)`](Self::delay).
    fn delay_with(&self, cycles: usize, options: impl Into<FlopOptions>) -> Port {
        let data = self.to_port_slice();
        if cycles == 0 {
            return concat([data]);
        }
        register(data, options.into(), Some(cycles))
    }

    /// Selects the falling edge when this signal is passed as a flop clock.
    fn negedge(&self) -> ClockEdge {
        ClockEdge {
            signal: self.to_port_slice(),
            falling: true,
        }
    }
}

impl<T: ConvertibleToPortSlice> LogicPort for T {}

/// A concrete flop clock and sampling edge. A bare port selects the rising edge.
#[derive(Clone)]
pub struct ClockEdge {
    signal: PortSlice,
    falling: bool,
}

impl<T: ConvertibleToPortSlice> From<T> for ClockEdge {
    fn from(clock: T) -> Self {
        Self {
            signal: clock.to_port_slice(),
            falling: false,
        }
    }
}

impl ConvertibleToPortSlice for ClockPin {
    fn to_port_slice(&self) -> PortSlice {
        self.slice().clone()
    }
}

/// A reset signal, its timing and polarity, and its unsigned reset value.
#[derive(Clone)]
pub struct Reset {
    signal: PortSlice,
    kind: ResetKind,
    value: BigUint,
}

macro_rules! reset_constructor {
    ($method:ident, $kind:ident, $doc:literal) => {
        #[doc = $doc]
        pub fn $method(
            signal: impl ConvertibleToPortSlice,
            value: impl Into<num_bigint::BigInt>,
        ) -> Self {
            Self {
                signal: signal.to_port_slice(),
                kind: ResetKind::$kind,
                value: value
                    .into()
                    .to_biguint()
                    .expect("reset value must be unsigned"),
            }
        }
    };
}
impl Reset {
    reset_constructor!(
        sync_high,
        SyncHigh,
        "Resets to this value on a clock edge while the signal is high."
    );
    reset_constructor!(
        sync_low,
        SyncLow,
        "Resets to this value on a clock edge while the signal is low."
    );
    reset_constructor!(
        async_high,
        AsyncHigh,
        "Asynchronously resets to this value when the signal goes high."
    );
    reset_constructor!(
        async_low,
        AsyncLow,
        "Asynchronously resets to this value when the signal goes low."
    );
}

/// Optional clock and reset for a flop. Borrow a pair to share its settings between flops.
#[derive(Clone, Default)]
pub struct FlopOptions {
    clock: Option<ClockEdge>,
    reset: Option<Reset>,
}

impl<C: Into<ClockEdge>> From<C> for FlopOptions {
    fn from(clock: C) -> Self {
        Self {
            clock: Some(clock.into()),
            reset: None,
        }
    }
}
impl From<Reset> for FlopOptions {
    fn from(reset: Reset) -> Self {
        Self {
            clock: None,
            reset: Some(reset),
        }
    }
}
impl<C: Into<ClockEdge>> From<(C, Reset)> for FlopOptions {
    fn from((clock, reset): (C, Reset)) -> Self {
        Self {
            clock: Some(clock.into()),
            reset: Some(reset),
        }
    }
}
impl<C: Into<ClockEdge> + Clone> From<&(C, Reset)> for FlopOptions {
    fn from(pair: &(C, Reset)) -> Self {
        pair.clone().into()
    }
}

/// Creates a gate in the containing definition and returns its occurrence-relative output.
fn build(kind: Primitive, width: usize, inputs: Vec<(String, LogicInput)>) -> Port {
    let mut signals = inputs
        .iter()
        .filter_map(|(_, input)| match input {
            LogicInput::Signal(signal) => Some(signal),
            _ => None,
        })
        .peekable();
    let parent = signals
        .peek()
        .expect("a primitive needs a signal for its wiring scope")
        .get_mod_def();
    let mut scope = None;
    // Check every input before modifying the design. Two occurrences of the same definition
    // share a body but cannot be wired to each other through an expression.
    for pin in signals {
        assert!(
            pin.get_directionality()
                .compatible_with(&PortDirectionality::Receiver),
            "{pin:?} is not a source"
        );
        assert!(
            Arc::ptr_eq(&parent.core, &pin.get_mod_def_core()),
            "primitive inputs belong to different module definitions"
        );
        if let Some(inst) = pin.port.get_mod_inst() {
            let path = &inst.hierarchy[..inst.hierarchy.len() - 1];
            if let Some(ref scope) = scope {
                assert_eq!(
                    scope, path,
                    "primitive inputs belong to different occurrences"
                );
            } else {
                scope = Some(path.to_vec());
            }
        }
    }
    let def = parent.primitive_def(kind.clone(), width);
    for (name, input) in &inputs {
        let value = match input {
            LogicInput::Signal(_) => continue,
            LogicInput::Integer(value) => value,
            LogicInput::Bits(tieoff) => &tieoff.value,
        };
        Tieoff::check_value(value, def.get_port(name).io().width());
    }
    let mut inst = parent.instantiate(&def, None, None);
    if let Some(mut path) = scope {
        path.append(&mut inst.hierarchy);
        inst = ModInst { hierarchy: path };
    }
    for (name, input) in inputs {
        let pin = inst.get_port(name);
        match input {
            LogicInput::Signal(src) => pin.connect(&src),
            LogicInput::Integer(value) => pin.tieoff(value),
            LogicInput::Bits(tieoff) => pin.tieoff(tieoff.value),
        }
    }
    inst.get_port(kind.output())
}

/// Connects a unary primitive to the full width of its operand.
fn unary(kind: Primitive, a: PortSlice) -> Port {
    build(kind, a.width(), vec![("a".into(), a.into())])
}

/// Infers the common data width from signals and explicitly sized literals.
fn data_width<'a>(inputs: impl IntoIterator<Item = &'a LogicInput>) -> usize {
    let mut widths = inputs.into_iter().filter_map(LogicInput::width);
    let width = widths
        .next()
        .expect("literal-only data needs an explicit width: use bits(width, value)");
    assert!(
        width > 0 && widths.all(|other| other == width),
        "primitive data widths must match and be positive"
    );
    width
}

/// Applies a binary operation to matching data widths, preserving operand order.
fn binary(kind: Primitive, a: LogicInput, b: LogicInput) -> Port {
    let width = data_width([&a, &b]);
    build(kind, width, vec![("a".into(), a), ("b".into(), b)])
}

/// Encodes negative signed literals into the same bit patterns used by ordinary tieoffs.
fn signed_binary(kind: Primitive, a: PortSlice, mut b: LogicInput) -> Port {
    if let LogicInput::Integer(value) = &mut b
        && value.sign() == num_bigint::Sign::Minus
    {
        let width = a.width();
        assert!(
            *value >= -(BigInt::from(1) << (width - 1)),
            "signed literal does not fit in {width} bits"
        );
        *value += BigInt::from(1) << width;
    }
    binary(kind, a.into(), b)
}

/// Counts and exponents never contribute to the width of the value being shifted or raised.
fn independent_rhs(kind: impl FnOnce(usize) -> Primitive, a: LogicInput, b: LogicInput) -> Port {
    let width = a
        .width()
        .expect("the left operand needs a data width: use bits(width, value)");
    let rhs_width = match &b {
        LogicInput::Integer(value) => usize::try_from(value.bits())
            .expect("literal width overflow")
            .max(1),
        _ => b.width().unwrap(),
    };
    build(
        kind(rhs_width),
        width,
        vec![("a".into(), a), ("b".into(), b)],
    )
}

/// Builds an indexed mux without expanding the unused address space into ports.
fn indexed_select<T: Into<LogicInput>>(
    sel: PortSlice,
    arms: impl IntoIterator<Item = T>,
    fallback: Option<LogicInput>,
) -> Port {
    let index_width = sel.width();
    let mut inputs = vec![("sel".to_string(), sel.into())];
    inputs.extend(
        arms.into_iter()
            .enumerate()
            .map(|(i, arm)| (format!("d{i}"), arm.into())),
    );
    let kind = Primitive::Select {
        index_width,
        arms: inputs.len() - 1,
        fallback: fallback.is_some(),
    };
    if let Some(fallback) = fallback {
        inputs.push(("fallback".to_owned(), fallback));
    }
    assert!(inputs.len() > 1, "select_from requires a complete table");
    let width = data_width(inputs[1..].iter().map(|(_, arm)| arm));
    build(kind, width, inputs)
}

/// Resolves the physical clock and connects D, clock and reset in the same scope.
fn register(data: PortSlice, options: FlopOptions, cycles: Option<usize>) -> Port {
    let clock = options.clock.unwrap_or_else(|| {
        let source = capture_clock(&data).unwrap_or_else(|reason| {
            let method = if cycles.is_some() {
                "delay_with"
            } else {
                "flop_with"
            };
            panic!(
                "Cannot infer a clock for {data:?} ({reason}). Pass an explicit clock to {method}()"
            );
        });
        source.into()
    });
    assert_eq!(clock.signal.width(), 1, "flop clock must be one bit");
    assert!(
        clock.signal.port.is_driver(),
        "flop clock must be a source with a defined direction"
    );
    let width = data.width();
    let mut inputs = vec![
        (
            (if cycles.is_some() { "in" } else { "d" }).into(),
            data.into(),
        ),
        ("clk".into(), clock.signal.into()),
    ];
    let reset = options.reset.map(|reset| {
        assert_eq!(reset.signal.width(), 1, "flop reset must be one bit");
        inputs.push(("rst".into(), reset.signal.into()));
        (reset.kind, reset.value)
    });
    let falling = clock.falling;
    let kind = match cycles {
        Some(cycles) => Primitive::Delay {
            cycles,
            falling,
            reset,
        },
        None => Primitive::Flop { falling, reset },
    };
    build(kind, width, inputs)
}

/// Resolve a data clock to a source in the scope where the register will be built.
fn capture_clock(data: &PortSlice) -> Result<PortSlice, String> {
    let pin = match data.clock_role()? {
        ClockRole::TimedBy(Clock::Pin(pin)) => pin,
        ClockRole::Unspecified => match data.get_mod_def().default_clock() {
            Some(Clock::Pin(pin)) => return Ok(pin.to_port_slice()),
            _ => return Err("no physical default clock".into()),
        },
        ClockRole::TimedBy(Clock::External(clock)) => {
            return Err(format!("external clock {} has no local pin", clock.name()));
        }
        role => return Err(format!("selected bits are marked {role:?}")),
    };
    let Port::ModInst { hierarchy, .. } = &data.port else {
        return Ok(pin.to_port_slice());
    };

    // A child can export its clock or receive it from a source in this parent.
    let clock = pin.slice().as_mod_inst_port_slice(hierarchy.clone());
    if clock.port.is_driver() {
        return Ok(clock);
    }
    let mut sources = clock
        .get_connections()
        .into_iter()
        .filter_map(|connection| match connection.other {
            ConnectedItem::PortSlice(source) if source.port.is_driver() => Some(source),
            _ => None,
        });
    let (Some(mut source), None) = (sources.next(), sources.next()) else {
        return Err(format!(
            "{clock:?} needs one directly connected clock source"
        ));
    };
    // Direct connections are stored relative to the containing definition.
    if let Port::ModInst {
        hierarchy: path, ..
    } = &mut source.port
    {
        path.splice(..0, hierarchy[..hierarchy.len() - 1].iter().cloned());
    }
    Ok(source)
}

impl Primitive {
    pub(crate) fn output(&self) -> &'static str {
        match self {
            Self::Flop { .. } => "q",
            Self::Delay { .. } => "out",
            _ => "y",
        }
    }

    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::Concat { .. } => "concat",
            Self::Delay { .. } => "delay",
            Self::And => "and",
            Self::Or => "or",
            Self::Xor => "xor",
            Self::Not => "not",
            Self::Add => "add",
            Self::Sub => "sub",
            Self::Neg => "neg",
            Self::Mul => "mul",
            Self::Div => "div",
            Self::Rem => "rem",
            Self::SDiv => "sdiv",
            Self::SRem => "srem",
            Self::Eq => "eq",
            Self::Ne => "ne",
            Self::Lt => "lt",
            Self::Le => "le",
            Self::Gt => "gt",
            Self::Ge => "ge",
            Self::SLt => "slt",
            Self::SLe => "sle",
            Self::SGt => "sgt",
            Self::SGe => "sge",
            Self::Shl { .. } => "shl",
            Self::Shr { .. } => "shr",
            Self::AShr { .. } => "ashr",
            Self::Pow { .. } => "pow",
            Self::ZeroExtend { .. } => "zero_extend",
            Self::SignExtend { .. } => "sign_extend",
            Self::ReduceAnd => "reduce_and",
            Self::ReduceOr => "reduce_or",
            Self::ReduceXor => "reduce_xor",
            Self::Select { .. } => "mux",
            Self::Flop { .. } => "flop",
        }
    }

    /// Comparisons take two data words and return a single bit.
    pub(crate) fn is_comparison(&self) -> bool {
        matches!(
            self,
            Self::Eq
                | Self::Ne
                | Self::Lt
                | Self::Le
                | Self::Gt
                | Self::Ge
                | Self::SLt
                | Self::SLe
                | Self::SGt
                | Self::SGe
        )
    }

    /// The port whose width identifies this primitive when instantiating it in another parent.
    pub(crate) fn data_width_pin(&self) -> &'static str {
        if self.is_comparison()
            || matches!(self, Self::ReduceAnd | Self::ReduceOr | Self::ReduceXor)
        {
            "a"
        } else {
            self.output()
        }
    }

    /// Operations that may bind directly to a word-wide arithmetic cell.
    pub(crate) fn is_arithmetic(&self) -> bool {
        self.is_comparison()
            || matches!(
                self,
                Self::Add
                    | Self::Sub
                    | Self::Neg
                    | Self::Mul
                    | Self::Div
                    | Self::Rem
                    | Self::SDiv
                    | Self::SRem
                    | Self::Shl { .. }
                    | Self::Shr { .. }
                    | Self::AShr { .. }
                    | Self::Pow { .. }
            )
    }

    /// Pure connectivity is permitted by every policy and requires no technology rule.
    pub(crate) fn is_wiring(&self) -> bool {
        matches!(
            self,
            Self::Concat { .. }
                | Self::ZeroExtend { .. }
                | Self::SignExtend { .. }
                | Self::Delay { cycles: 0, .. }
        )
    }

    /// Produces a deterministic definition name for explicitly instantiated primitives.
    fn definition_name(&self, width: usize) -> String {
        let stem = format!("topstitch_{}_{width}", self.label());
        match self {
            Self::Shl { amount_width }
            | Self::Shr { amount_width }
            | Self::AShr { amount_width } => format!("{stem}_{amount_width}"),
            Self::Pow { exponent_width } => format!("{stem}_{exponent_width}"),
            Self::ZeroExtend { input_width } | Self::SignExtend { input_width } => {
                format!("{stem}_{input_width}")
            }
            Self::Select {
                index_width,
                arms,
                fallback,
            } => format!(
                "{stem}_{index_width}_{arms}_{}",
                if *fallback { "default" } else { "full" }
            ),
            Self::Concat { widths } => format!(
                "{stem}_{}",
                widths
                    .iter()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join("_")
            ),
            Self::Flop { falling, reset } | Self::Delay { falling, reset, .. } => {
                let stem = if let Self::Delay { cycles, .. } = self {
                    format!("{stem}_{cycles}")
                } else {
                    stem
                };
                let edge = if *falling { "neg" } else { "pos" };
                match reset {
                    Some((kind, val)) => format!("{stem}_{edge}_{kind:?}_{val:x}"),
                    None => format!("{stem}_{edge}"),
                }
            }
            _ => stem,
        }
    }

    /// Declares the generated sequential boundary's clock, data, and reset roles.
    pub(crate) fn annotate_clock_ports(&self, def: &ModDef) {
        let (data, output, reset) = match self {
            Self::Flop { reset, .. } => ("d", "q", reset),
            Self::Delay {
                cycles: 1.., reset, ..
            } => ("in", "out", reset),
            _ => return,
        };
        let clock = def.get_port("clk").declare_clock().unwrap();
        def.get_port(data).set_clock(&clock).unwrap();
        def.get_port(output).set_clock(&clock).unwrap();
        if matches!(self, Self::Delay { .. }) && def.has_port(DELAY_STAGES_PORT) {
            def.get_port(DELAY_STAGES_PORT).set_clock(&clock).unwrap();
        }
        if let Some((kind, _)) = reset {
            let rst = def.get_port("rst");
            match kind {
                ResetKind::AsyncLow | ResetKind::AsyncHigh => rst.set_async().unwrap(),
                ResetKind::SyncLow | ResetKind::SyncHigh => rst.set_clock(&clock).unwrap(),
            }
        }
    }

    /// Lists the formal ports in the order used by both structural and inline emission.
    fn ports(&self, width: usize) -> Vec<(String, IO)> {
        let mut ports = Vec::new();
        match self {
            Self::ReduceAnd | Self::ReduceOr | Self::ReduceXor => {
                return vec![("a".into(), IO::Input(width)), ("y".into(), IO::Output(1))];
            }
            Self::ZeroExtend { input_width } | Self::SignExtend { input_width } => {
                assert!(
                    *input_width > 0 && *input_width <= width,
                    "extension needs 0 < input width <= output width; slice to narrow"
                );
                ports.push(("a".into(), IO::Input(*input_width)));
            }
            Self::Shl {
                amount_width: rhs_width,
            }
            | Self::Shr {
                amount_width: rhs_width,
            }
            | Self::AShr {
                amount_width: rhs_width,
            }
            | Self::Pow {
                exponent_width: rhs_width,
            } => {
                assert!(
                    *rhs_width > 0,
                    "shift count or exponent width must be positive"
                );
                ports.push(("a".into(), IO::Input(width)));
                ports.push(("b".into(), IO::Input(*rhs_width)));
            }
            Self::Concat { widths } => {
                assert!(
                    !widths.contains(&0)
                        && widths.iter().try_fold(0usize, |s, w| s.checked_add(*w)) == Some(width),
                    "invalid concat widths"
                );
                ports.extend(
                    widths
                        .iter()
                        .enumerate()
                        .map(|(i, w)| (format!("d{i}"), IO::Input(*w))),
                );
            }
            Self::Delay { cycles: 0, .. } => {
                ports.push(("in".into(), IO::Input(width)));
            }
            Self::Flop { reset, .. } | Self::Delay { reset, .. } => {
                let d = if let Self::Delay { cycles, .. } = self {
                    assert!(
                        width.checked_mul(*cycles).is_some(),
                        "invalid delay dimensions"
                    );
                    "in"
                } else {
                    "d"
                };
                ports.push((d.into(), IO::Input(width)));
                ports.push(("clk".into(), IO::Input(1)));
                if let Some((_, value)) = reset {
                    assert!(
                        value.bits() <= width as u64,
                        "reset value does not fit flop width {width}"
                    );
                    ports.push(("rst".into(), IO::Input(1)));
                }
            }
            Self::Select {
                index_width,
                arms,
                fallback,
            } => {
                assert!(*index_width > 0, "mux selector must have positive width");
                let capacity = if *index_width < usize::BITS as usize {
                    Some(1usize << index_width)
                } else {
                    None
                };
                if *fallback {
                    assert!(
                        capacity.is_none_or(|n| *arms <= n),
                        "too many arms for {index_width}-bit select_from_or"
                    );
                } else {
                    assert_eq!(
                        capacity,
                        Some(*arms),
                        "select_from needs a complete table for a {index_width}-bit index; use select_from_or for a partial table"
                    );
                }
                ports.push(("sel".into(), IO::Input(*index_width)));
                ports.extend((0..*arms).map(|i| (format!("d{i}"), IO::Input(width))));
                if *fallback {
                    ports.push(("fallback".into(), IO::Input(width)));
                }
            }
            _ => {
                ports.push(("a".into(), IO::Input(width)));
                if !matches!(self, Self::Not | Self::Neg) {
                    ports.push(("b".into(), IO::Input(width)));
                }
            }
        }
        let output_width = if self.is_comparison() { 1 } else { width };
        ports.push((self.output().into(), IO::Output(output_width)));
        if let Self::Delay { cycles, .. } = self {
            let stages = cycles
                .checked_add(1)
                .and_then(|n| width.checked_mul(n))
                .expect("delay tap bus width overflow");
            ports.push((DELAY_STAGES_PORT.into(), IO::Output(stages)));
        }
        ports
    }
}

macro_rules! logic_operators {
    ($receiver:ty) => {
        impl Not for $receiver {
            type Output = Port;
            fn not(self) -> Port {
                unary(Primitive::Not, self.to_port_slice())
            }
        }
        impl Neg for $receiver {
            type Output = Port;
            fn neg(self) -> Port {
                unary(Primitive::Neg, self.to_port_slice())
            }
        }
        binary_operator!($receiver, BitAnd, bitand, And);
        binary_operator!($receiver, BitOr, bitor, Or);
        binary_operator!($receiver, BitXor, bitxor, Xor);
        binary_operator!($receiver, Add, add, Add);
        binary_operator!($receiver, Sub, sub, Sub);
        binary_operator!($receiver, Mul, mul, Mul);
        binary_operator!($receiver, Div, div, Div);
        binary_operator!($receiver, Rem, rem, Rem);
        binary_operator!(
            $receiver, Shl, shl, independent_rhs,
            |amount_width| Primitive::Shl { amount_width };
            Tieoff
        );
        binary_operator!(
            $receiver, Shr, shr, independent_rhs,
            |amount_width| Primitive::Shr { amount_width };
            Tieoff
        );
    };
}
macro_rules! binary_operator {
    // Only data operands of matching width can infer a literal's width from the other operand.
    ($receiver:ty, $trait:ident, $method:ident, $kind:ident) => {
        binary_operator!($receiver, $trait, $method, binary, Primitive::$kind;
            i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize,
            BigInt, BigUint, Tieoff);
    };
    ($receiver:ty, $trait:ident, $method:ident, $build:ident, $kind:expr; $($literal:ty),+) => {
        impl<R: Into<LogicInput>> $trait<R> for $receiver {
            type Output = Port;
            fn $method(self, rhs: R) -> Port {
                $build($kind, self.into(), rhs.into())
            }
        }
        // Rust requires concrete left-hand types when implementing a standard operator for a foreign type.
        $(
            impl $trait<$receiver> for $literal {
                type Output = Port;
                fn $method(self, rhs: $receiver) -> Port {
                    $build($kind, self.into(), rhs.into())
                }
            }
            impl $trait<$receiver> for &$literal {
                type Output = Port;
                fn $method(self, rhs: $receiver) -> Port {
                    $build($kind, self.into(), rhs.into())
                }
            }
        )+
    };
}

logic_operators!(Port);
logic_operators!(&Port);
logic_operators!(PortSlice);
logic_operators!(&PortSlice);
logic_operators!(crate::PackedView<'_>);
logic_operators!(&crate::PackedView<'_>);
