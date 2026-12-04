use cobalt_ll::*;

fn func<'a>(m: &'a Module, name: &str) -> &'a Function {
    m.functions.iter().find(|f| f.name == name).unwrap()
}

#[test]
fn hex_floats() {
    use cobalt_ll::parse::hex_float;
    assert_eq!(hex_float("400921FB54442D18").unwrap(), std::f64::consts::PI);
    assert_eq!(hex_float("L00000000000000003FFF000000000000").unwrap(), 1.0);
    assert_eq!(hex_float("L00000000000000004000800000000000").unwrap(), 3.0);
    assert_eq!(hex_float("K3FFF8000000000000000").unwrap(), 1.0);
    assert_eq!(hex_float("KC000C000000000000000").unwrap(), -3.0);
    assert_eq!(hex_float("H3C00").unwrap(), 1.0);
    assert_eq!(hex_float("R3F80").unwrap(), 1.0);
}

#[test]
fn globals_and_types() {
    let m = parse_module(
        r#"
%struct.S = type { i32, [4 x i8], ptr }
%struct.O = type opaque
@a = hidden global i32 -5, align 4
@b = external hidden global i32, align 4
@c = private unnamed_addr constant [3 x i8] c"hi\00", align 1
@d = internal global %struct.S { i32 1, [4 x i8] zeroinitializer, ptr getelementptr inbounds (i8, ptr @c, i32 1) }, align 4
@e = weak global ptr @a, section "x", align 8
@f = alias i32, ptr @a
@"\01luau::print" = external global i32
"#,
    )
    .unwrap();
    assert_eq!(m.types["struct.S"], Type::Struct(vec![Type::Int(32), Type::Array(4, Box::new(Type::Int(8))), Type::Ptr], false));
    assert_eq!(m.types["struct.O"], Type::Opaque);
    let g = |n: &str| m.globals.iter().find(|g| g.name == n).unwrap();
    assert_eq!(g("a").init, Some(Const::Int(-5)));
    assert_eq!(g("b").init, None);
    assert_eq!(g("c").init, Some(Const::Bytes(b"hi\0".to_vec())));
    assert!(g("c").constant && g("c").linkage == Linkage::Private);
    assert_eq!(g("e").align, 8);
    assert_eq!(g("e").section.as_deref(), Some("x"));
    assert_eq!(g("e").linkage, Linkage::Weak);
    let Some(Const::Struct(f)) = &g("d").init else { panic!() };
    assert!(matches!(&f[2].v, Value::Const(Const::Expr(e)) if matches!(**e, ConstExpr::Gep { .. })));
    assert_eq!(m.aliases[0].name, "f");
    assert!(m.globals.iter().any(|g| g.name == "luau::print"));
}

#[test]
fn functions_and_control_flow() {
    let m = parse_module(
        r#"
define hidden range(i32 -1, 23) i32 @sw(i32 noundef %0) local_unnamed_addr #0 {
  %2 = alloca [4 x i32], i32 %0, align 16
  %3 = alloca i64, align 8
  switch i32 %0, label %5 [
    i32 1, label %4
    i32 -2, label %4
  ]

4:                                                ; preds = %1, %1
  br label %5

5:                                                ; preds = %4, %1
  %6 = phi i32 [ 7, %4 ], [ -1, %1 ]
    #dbg_value(i32 %6, !12, !DIExpression(), !13)
  ret i32 %6
}

declare i32 @printf(ptr noundef, ...) #1

attributes #0 = { nounwind "wasm-export-name"="sw" }
attributes #1 = { nofree }
"#,
    )
    .unwrap();
    let f = func(&m, "sw");
    assert_eq!(f.export_name(), Some("sw"));
    assert_eq!(f.blocks.len(), 3);
    assert_eq!(f.blocks[0].name, "1");
    let Op::Alloca { count, align, .. } = &f.blocks[0].instrs[0].op else { panic!() };
    assert_eq!((count.v.clone(), *align), (Value::Local(0), 16));
    let Op::Alloca { count, align, .. } = &f.blocks[0].instrs[1].op else { panic!() };
    assert_eq!((count.v.clone(), *align), (Value::Const(Const::Int(1)), 8));
    let Op::Switch { default, cases, .. } = &f.blocks[0].instrs[2].op else { panic!() };
    assert_eq!((*default, cases.clone()), (2, vec![(1, 1), (-2, 1)]));
    let Op::Phi { incoming, .. } = &f.blocks[2].instrs[0].op else { panic!() };
    assert_eq!(incoming[1], (Value::Const(Const::Int(-1)), 0));
    assert_eq!(f.blocks[2].instrs.len(), 2);
    let p = func(&m, "printf");
    assert!(p.is_decl() && p.varargs);
}

#[test]
fn calls_invoke_landingpad() {
    let m = parse_module(
        r#"
define i32 @f(ptr byval(%struct.P) align 4 %0, ptr %fp) personality ptr @__gxx_personality_v0 {
entry:
  %1 = tail call i32 (ptr, ...) @printf(ptr noundef nonnull dereferenceable(1) @.str, i32 noundef 3, double 1.5)
  %2 = call range(i32 0, 33) i32 @llvm.ctpop.i32(i32 %1)
  %3 = invoke noundef i32 %fp(i32 noundef %2) #4
          to label %ok unwind label %lp

ok:
  ret i32 %3

lp:
  %4 = landingpad { ptr, i32 }
          cleanup
          catch ptr @_ZTI3Err
          catch ptr null
  resume { ptr, i32 } %4
}
"#,
    )
    .unwrap();
    let f = func(&m, "f");
    assert!(f.params[0].byval.is_some());
    assert!(matches!(&f.personality, Some(TV { v: Value::Const(Const::Global(n)), .. }) if n == "__gxx_personality_v0"));
    let Op::Call { fnty, callee, args, .. } = &f.blocks[0].instrs[0].op else { panic!() };
    assert!(matches!(fnty, Some(Type::Func(_, p, true)) if p.len() == 1));
    assert_eq!(callee, &Callee::Global("printf".into()));
    assert_eq!(args.len(), 3);
    assert_eq!(args[2].tv.v, Value::Const(Const::Float(1.5)));
    let Op::Invoke { callee, normal, unwind, .. } = &f.blocks[0].instrs[2].op else { panic!() };
    assert_eq!(callee, &Callee::Value(Value::Local(1)));
    assert_eq!((*normal, *unwind), (1, 2));
    let Op::LandingPad { cleanup, clauses, .. } = &f.blocks[2].instrs[0].op else { panic!() };
    assert!(*cleanup);
    assert_eq!(clauses.len(), 2);
}

#[test]
fn instruction_flags() {
    let m = parse_module(
        r#"
define i32 @g(i32 %a, i32 %b, float %x) {
  %1 = add nuw nsw i32 %a, %b
  %2 = or disjoint i32 %1, 1
  %3 = zext nneg i32 %2 to i64
  %4 = fadd fast float %x, 0x3FF0000000000000
  %5 = icmp samesign ult i32 %a, %b
  %6 = getelementptr inbounds nuw [4 x i32], ptr null, i32 0, i32 %a
  %7 = extractvalue { i32, i1 } zeroinitializer, 1
  ret i32 %2
}
"#,
    )
    .unwrap();
    let b = &func(&m, "g").blocks[0].instrs;
    assert!(matches!(b[0].op, Op::Bin { flags: Flags { nuw: true, nsw: true, .. }, .. }));
    assert!(matches!(b[1].op, Op::Bin { op: BinOp::Or, flags: Flags { disjoint: true, .. }, .. }));
    assert!(matches!(b[2].op, Op::Cast { op: CastOp::ZExt, flags: Flags { disjoint: true, .. }, .. }));
    assert!(matches!(&b[3].op, Op::Bin { op: BinOp::FAdd, b: Value::Const(Const::Float(x)), .. } if *x == 1.0));
    assert!(matches!(b[4].op, Op::ICmp { pred: ICmp::Ult, .. }));
    assert!(matches!(&b[5].op, Op::Gep { indices, inbounds: true, .. } if indices.len() == 2));
    assert!(matches!(&b[6].op, Op::ExtractValue { idx, .. } if idx == &vec![1]));
}
