//! # Cryo
//!
//! Scripting language of the Cryo Engine. Simple, stable and predictable:
//!
//! ```text
//! script Player {
//!     prop speed: num = 5
//!     var points = 0
//!
//!     on update(dt) {
//!         let dir = vec3(input.axis("horizontal"), 0, -input.axis("vertical"))
//!         self.position += dir * speed * dt
//!     }
//! }
//! ```

pub mod ast;
pub mod interp;
pub mod lexer;
pub mod parser;

pub use ast::{Script, Type};
pub use interp::{default_props, DebugHook, Host, Instance, NullHost, Snapshot, Value, BUILTINS};
pub use parser::{parse, validate};

use std::fmt;

/// Compile-time or runtime error, always with the script line.
#[derive(Debug, Clone, PartialEq)]
pub struct CryoError {
    pub line: usize,
    pub message: String,
}

impl CryoError {
    pub fn new(line: usize, message: impl Into<String>) -> Self {
        CryoError { line, message: message.into() }
    }
}

impl fmt::Display for CryoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for CryoError {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    fn run(body: &str) -> Result<Vec<String>, CryoError> {
        let src = format!("script T {{\n{body}\n}}");
        let script = Rc::new(parse(&src)?);
        let mut host = NullHost::new();
        let mut inst = Instance::new(script, &mut host)?;
        inst.call_event("start", &[], &mut host)?;
        Ok(host.logs)
    }

    fn ok(body: &str) -> Vec<String> {
        run(body).unwrap_or_else(|e| panic!("unexpected error: {e}"))
    }

    fn fail(body: &str) -> String {
        run(body).expect_err("should fail").message
    }

    #[test]
    fn arithmetic_and_precedence() {
        assert_eq!(ok("on start() { log(1 + 2 * 3, (1 + 2) * 3, 7 % 3, -2 * 2) }"), ["7 9 1 -4"]);
        assert_eq!(ok("on start() { log(10 / 4, 3 > 2 and not (1 == 2)) }"), ["2.5 true"]);
    }

    #[test]
    fn fields_and_functions() {
        let out = ok("prop speed: num = 2\nvar total = 0\n\
            fn double(x: num) -> num { return x * 2 }\n\
            on start() { total += double(speed) \n total += 1 \n log(total) }");
        assert_eq!(out, ["5"]);
    }

    #[test]
    fn vectors() {
        let out = ok("on start() {\n var p = vec3(1, 2, 3)\n p.y = 10\n p += vec3(1) * 2\n log(p, length(vec3(3, 4, 0))) }");
        assert_eq!(out, ["(3, 12, 5) 5"]);
    }

    #[test]
    fn loops_and_lists() {
        let out = ok("on start() {\n var s = 0\n for i in 0..5 { if i == 3 { continue } \n s += i }\n\
            let l = [1, 2, 3]\n l.push(4)\n for x in l { s += x }\n log(s, len(l), l[0]) }");
        assert_eq!(out, ["17 4 1"]);
    }

    #[test]
    fn if_else_and_while() {
        let out = ok("on start() {\n var n = 0\n while true { n += 1 \n if n >= 4 { break } }\n\
            if n < 2 { log(\"a\") } else if n == 4 { log(\"b\") } else { log(\"c\") } }");
        assert_eq!(out, ["b"]);
    }

    #[test]
    fn text() {
        assert_eq!(ok("on start() { log(\"points: \" + 3, \"abc\".upper()) }"), ["points: 3 ABC"]);
    }

    #[test]
    fn minus_on_new_line_is_another_statement() {
        assert_eq!(ok("on start() {\n let a = 5\n -a\n log(a) }"), ["5"]);
    }

    #[test]
    fn let_is_immutable() {
        assert!(fail("on start() { let a = 1 \n a = 2 }").contains("immutable"));
    }

    #[test]
    fn types_are_checked() {
        assert!(fail("prop v: num = \"hi\"").contains("expects `num`"));
        assert!(fail("fn f(x: num) { }\n on start() { f(true) }").contains("expects `num`"));
        assert!(fail("on start() { if 1 { } }").contains("bool"));
    }

    #[test]
    fn safe_errors() {
        assert!(fail("on start() { log(1 / 0) }").contains("division by zero"));
        assert!(fail("on start() { let l = [1] \n log(l[1]) }").contains("out of range"));
        assert!(fail("on start() { while true { } }").contains("too long"));
        assert!(fail("on start() { log(x) }").contains("was not declared"));
        assert!(fail("fn f() { f() }\n on start() { f() }").contains("recursion"));
    }

    #[test]
    fn maps() {
        let out = ok(r#"on start() {
            var inv = { coins: 2, "red key": true }
            inv.coins += 3
            inv["gems"] = 1
            log(inv.coins, inv["red key"], inv.missing, inv.len())
            for k in inv { log(k) }
            inv.remove("gems")
            log(inv.has("gems"), inv)
        }"#);
        assert_eq!(out, ["5 true nil 3", "coins", "gems", "red key", "false {coins: 5, red key: true}"]);
    }

    #[test]
    fn match_statement() {
        let out = ok(r#"
        fn kind(x) -> text {
            match x {
                1, 2 => return "low"
                "a" => { return "letter" }
                else => return "other"
            }
            return "never"
        }
        on start() { log(kind(2), kind("a"), kind(9)) }"#);
        assert_eq!(out, ["low letter other"]);
    }

    #[test]
    fn state_machines() {
        let src = r#"script Door {
            var state = "a variable may still be called state"
            on start() { log("start") }
            on open() { goto opened }
            state closed {
                on enter() { log("enter closed") }
                on update(dt) { log("closed", state_time()) }
                on exit() { log("exit closed") }
            }
            state opened {
                on enter() { log("enter opened") }
                on update(dt) { log("opened", current_state()); goto closed; log("unreachable") }
            }
        }"#;
        let script = Rc::new(parse(src).unwrap());
        let mut host = NullHost::new();
        let mut inst = Instance::new(script, &mut host).unwrap();
        inst.call_event("start", &[], &mut host).unwrap();
        inst.call_event("update", &[Value::Num(0.5)], &mut host).unwrap();
        inst.call_event("open", &[], &mut host).unwrap();
        inst.call_event("update", &[Value::Num(0.5)], &mut host).unwrap();
        assert_eq!(
            host.logs,
            [
                "start", "enter closed", "closed 0.5", "exit closed", "enter opened",
                "opened opened", "enter closed"
            ]
        );
        assert_eq!(inst.state_name(), "closed");
        assert!(fail("on start() { goto nowhere }").contains("no state `nowhere`"));
    }

    #[test]
    fn text_and_list_helpers() {
        let out = ok(r#"on start() {
            var l = [3, 1, 2]
            l.sort()
            l.insert(0, 0)
            log(l, l.index_of(2), l.join("-"), range(3))
            log("a,b,c".split(","), " hi ".trim(), "frost".sub(1, 3), "frost"[0])
            log(format("{} of {}", 2, 5), type(l), move_toward(0, 10, 4), wrap(370, 0, 360))
        }"#);
        assert_eq!(out, ["[0, 1, 2, 3] 2 0-1-2-3 [0, 1, 2]", "[a, b, c] hi ros f", "2 of 5 list 4 10"]);
    }

    #[test]
    fn syntax_error_has_line() {
        let e = parse("script A {\n on start() {\n let = 3\n }\n}").unwrap_err();
        assert_eq!(e.line, 3);
    }

    #[test]
    fn default_props_are_evaluated() {
        let s = Rc::new(parse("script A { prop a: num = 2 * 3\n var b = 1\n prop c = vec3(1) }").unwrap());
        let p = default_props(&s);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].2, Value::Num(6.0));
        assert_eq!(p[1].2, Value::Vec3([1.0; 3]));
    }

    #[test]
    fn a_breakpoint_records_every_step_to_the_end_of_the_event() {
        let src = "script T {\n var total = 0\n on update(dt) {\n let a = 2\n var b = a * 3\n b += 1\n total = b\n }\n}";
        let script = std::rc::Rc::new(parse(src).unwrap());
        let mut host = NullHost::new();
        let mut inst = Instance::new(script, &mut host).unwrap();
        let mut hook = DebugHook::default();
        hook.breakpoints.insert(5); // `var b = a * 3`
        inst.debug = Some(Box::new(hook));
        inst.call_event("update", &[Value::Num(0.016)], &mut host).unwrap();
        let d = inst.debug.as_ref().unwrap();
        assert!(d.hit);
        let lines: Vec<usize> = d.trace.iter().map(|s| s.line).collect();
        assert_eq!(lines, vec![5, 6, 7], "from the breakpoint to the end of the event");
        // at line 6, `b` already holds 6 and `a` is 2; the stack is the handler
        let at6 = &d.trace[1];
        assert!(at6.locals.contains(&("b".into(), "6".into())), "{:?}", at6.locals);
        assert!(at6.locals.contains(&("a".into(), "2".into())));
        assert_eq!(at6.stack, vec!["update".to_string()]);
        assert!(d.trace[2].fields.contains(&("total".into(), "0".into())), "the field changes only after line 7");
        // while a recording waits for the debugger, nothing more is recorded
        inst.call_event("update", &[Value::Num(0.016)], &mut host).unwrap();
        assert_eq!(inst.debug.as_ref().unwrap().trace.len(), 3);
    }

    #[test]
    fn modern_syntax_interpolation_ternary_coalesce_bitwise_power_comments() {
        let out = ok(r#"/* block comment
            across multiple lines */
            on start() {
                let hp = 75
                let max = 100
                log(f"HP: {hp}/{max} ({hp == 75 ? "ok" : "bad"})")
                let maybe = nil
                let a = maybe ?? 42
                let b = 0 ?? 99
                let hex = 0xFF
                let big = 1_000
                var m = 17
                m %= 5
                let pow = 2 ** 3 ** 2
                let bits = (0x0F & 0x3C) | (1 << 4) ^ (8 >> 1)
                let neg_zero = -0.0
                log(a, b, hex, big, m, pow, bits, neg_zero)
            }"#);
        assert_eq!(out, ["HP: 75/100 (ok)", "42 0 255 1000 2 512 28 0"]);
    }

    #[test]
    fn new_math_vector_list_map_builtins() {
        let out = ok(r#"on start() {
            let a = vec3(3, 4, 0)
            let b = vec3(0, 4, 0)
            log(a.length_sq(), a.distance(b), a.dot(b), vec3(1, 0, 0).cross(vec3(0, 1, 0)))
            log(vec3(-2, 5, -3).abs(), vec3(1, 9, 2).xz(), vec3(6, 8, 0).clamp_length(5))
            log(vec3(1, -1, 0).reflect(vec3(0, 1, 0)), vec3(3, 4, 0).project(vec3(1, 0, 0)))
            log(round(remap(5, 0, 10, 100, 200)), round(smoothstep(0, 10, 5) * 100), round(fract(3.25) * 100))
            log(round(TAU * 100), round(E * 100), round(lerp_angle(350, 10, 0.5)))
            var l = [1, 2, 3, 4]
            l.extend([5, 6])
            let empty_l = []
            var mp = { a: 1 }
            mp.merge({ b: 2 })
            let empty_m = {}
            log(l.slice(1, 4), empty_l.is_empty(), l.is_empty(), empty_m.is_empty(), mp.b)
            seed_random(12345)
            let r1 = random()
            seed_random(12345)
            let r2 = random()
            log(r1 == r2, damp(0, 10, 5, 0.2) > 5)
        }"#);
        assert_eq!(
            out,
            [
                "25 3 16 (0, 0, 1)",
                "(2, 5, 3) (1, 0, 2) (3, 4, 0)",
                "(1, 1, 0) (3, 0, 0)",
                "150 50 25",
                "628 272 360",
                "[2, 3, 4] true false true 2",
                "true true",
            ]
        );
    }

    #[test]
    fn safety_cycles_eval_order_goto_and_validation() {
        // Cyclic lists and maps must never stack-overflow on equality or Display
        let out = ok(r#"on start() {
            var a = [1]
            a.push(a)
            var b = [1]
            b.push(b)
            var c = [2]
            c.push(c)
            let s = f"{a}"
            log(a == a, a == b, a == c, s.contains("[...]"))
        }"#);
        assert_eq!(out, ["true true false true"]);

        // Compound assignment evaluates index ONCE; method calls evaluate receiver BEFORE args
        let out = ok(r#"
            var calls = 0
            fn idx() { calls += 1; return 0 }
            var order = []
            fn rec() { order.push("recv"); return [10, 20] }
            fn arg() { order.push("arg"); return 30 }
            on start() {
                var arr = [5]
                arr[idx()] += 7
                let x = rec()
                let _ = rec().push(arg())
                log(calls, arr[0], order.join(","))
            }
        "#);
        assert_eq!(out, ["1 12 recv,recv,arg"]);

        // `goto` inside a helper function unwinds cleanly into the target state
        let src = r#"script SM {
            fn switch_now() { goto done; log("never_fn") }
            on start() { goto idle }
            state idle {
                on update(dt) { switch_now(); log("never_state") }
            }
            state done {
                on enter() { log("entered_done") }
            }
        }"#;
        let script = Rc::new(parse(src).unwrap());
        assert!(validate(&script).is_empty());
        let mut host = NullHost::new();
        let mut inst = Instance::new(script, &mut host).unwrap();
        inst.call_event("start", &[], &mut host).unwrap();
        inst.call_event("update", &[Value::Num(0.016)], &mut host).unwrap();
        assert_eq!(host.logs, ["entered_done"]);
        assert_eq!(inst.state_name(), "done");

        // Static validation catches invalid goto, break/continue outside loops, duplicate params
        let bad_goto = parse("script S { on start() { goto missing_state } }").unwrap();
        let errs = validate(&bad_goto);
        assert_eq!(errs.len(), 1);
        assert!(errs[0].message.contains("missing_state"));
        assert!(parse("script S { on start() { break } }").is_err());
        assert!(parse("script S { on start() { continue } }").is_err());
        assert!(parse("script S { fn f(a, a) { return a } }").is_err());
    }
}
