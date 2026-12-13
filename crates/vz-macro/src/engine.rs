//! Script Engine（Rhai）。スクリプト言語に依存するのはこのファイルだけ。
//! ほかの言語にするときは、`check` と `run` を同じ形で実装し直す。

use crate::api::{self, CommandSpec, Value, ValueType};
use crate::runner::{Limits, Link, MacroError};
use rhai::{Dynamic, Engine, EvalAltResult, ImmutableString, NativeCallContext, Position, Scope};
use std::any::TypeId;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// スクリプトの `editor`。
#[derive(Clone)]
struct EditorObject;

/// スクリプトの `vz`（`vz.execute("cursor.home")`）。
#[derive(Clone)]
struct VzObject;

/// `vz.execute` に渡せる引数の数（ID を除く）。
const MAX_EXECUTE_ARGS: usize = 4;

fn new_engine(limits: &Limits) -> Engine {
    // 標準の関数（文字列・配列・算術）。ファイル・時刻・モジュールの読み込みは機能ごと外している
    let mut engine = Engine::new();
    engine
        .set_max_operations(limits.max_operations)
        .set_max_string_size(64 * 1024 * 1024)
        .set_max_array_size(1_000_000)
        .set_max_map_size(1_000_000)
        .set_max_call_levels(64)
        .disable_symbol("eval");
    engine.register_type_with_name::<EditorObject>("Editor");
    engine.register_type_with_name::<VzObject>("Vz");
    engine
}

fn type_id(ty: ValueType) -> TypeId {
    match ty {
        ValueType::Unit => TypeId::of::<()>(),
        ValueType::Bool => TypeId::of::<bool>(),
        ValueType::Int => TypeId::of::<i64>(),
        ValueType::Str => TypeId::of::<ImmutableString>(),
        ValueType::List => TypeId::of::<rhai::Array>(),
    }
}

fn to_value(value: &Dynamic) -> Option<Value> {
    if value.is_unit() {
        Some(Value::Unit)
    } else if let Ok(v) = value.as_bool() {
        Some(Value::Bool(v))
    } else if let Ok(v) = value.as_int() {
        Some(Value::Int(v))
    } else {
        value
            .clone()
            .into_immutable_string()
            .ok()
            .map(|s| Value::Str(s.to_string()))
    }
}

fn to_dynamic(value: Value) -> Dynamic {
    match value {
        Value::Unit => Dynamic::UNIT,
        Value::Bool(v) => v.into(),
        Value::Int(v) => v.into(),
        Value::Str(v) => v.into(),
        Value::List(v) => v
            .into_iter()
            .map(Dynamic::from)
            .collect::<rhai::Array>()
            .into(),
    }
}

fn runtime_error(message: impl Into<String>, pos: Position) -> Box<EvalAltResult> {
    Box::new(EvalAltResult::ErrorRuntime(
        Dynamic::from(message.into()),
        pos,
    ))
}

fn call(
    link: &Link,
    spec: &'static CommandSpec,
    args: Vec<Value>,
    pos: Position,
) -> Result<Dynamic, Box<EvalAltResult>> {
    let args = spec
        .complete_args(args)
        .map_err(|e| runtime_error(e, pos))?;
    match link.call(spec.id, args) {
        Ok(value) => Ok(to_dynamic(value)),
        // 止めたときは、スクリプトの try で受け止められない打ち切りにする
        Err(_) if link.is_stopped() => {
            Err(Box::new(EvalAltResult::ErrorTerminated(Dynamic::UNIT, pos)))
        }
        Err(e) => Err(runtime_error(e, pos)),
    }
}

/// `editor.<method>(...)` と `vz.execute(id, ...)` を登録する。
fn register_api(engine: &mut Engine, link: &Rc<Link>) {
    for spec in api::COMMANDS {
        let required = spec
            .args
            .iter()
            .filter(|a| a.default == api::ArgDefault::Required)
            .count();
        for arity in required..=spec.args.len() {
            let mut types = vec![TypeId::of::<EditorObject>()];
            types.extend(spec.args[..arity].iter().map(|a| type_id(a.ty)));
            let link = Rc::clone(link);
            engine.register_raw_fn(spec.method, types, move |ctx: NativeCallContext, args| {
                let values = args[1..].iter().filter_map(|a| to_value(a)).collect();
                call(&link, spec, values, ctx.call_position())
            });
        }
    }
    for arity in 0..=MAX_EXECUTE_ARGS {
        let mut types = vec![TypeId::of::<VzObject>(), TypeId::of::<ImmutableString>()];
        types.extend(std::iter::repeat_n(TypeId::of::<Dynamic>(), arity));
        let link = Rc::clone(link);
        engine.register_raw_fn("execute", types, move |ctx: NativeCallContext, args| {
            let pos = ctx.call_position();
            let id = args[1].clone().into_immutable_string().unwrap_or_default();
            let spec = api::command(&id)
                .ok_or_else(|| runtime_error(format!("コマンド {id} はありません"), pos))?;
            let mut values = Vec::new();
            for arg in &args[2..] {
                values.push(to_value(arg).ok_or_else(|| {
                    runtime_error(format!("{id} に渡せない値です（{}）", arg.type_name()), pos)
                })?);
            }
            call(&link, spec, values, pos)
        });
    }
}

/// Rhai のエラーを、行・桁と日本語の理由にする。
fn to_error(mut err: EvalAltResult, stopped: bool) -> MacroError {
    // 関数の中で起きたエラーは、その中のエラーを見せる
    while let EvalAltResult::ErrorInFunctionCall(_, _, inner, _) = err {
        err = *inner;
    }
    let pos = err.position();
    let message = match &err {
        EvalAltResult::ErrorTerminated(..) if stopped => "ESC で停止しました".to_owned(),
        EvalAltResult::ErrorTerminated(..) => "停止しました".to_owned(),
        EvalAltResult::ErrorTooManyOperations(..) => {
            "処理が多すぎるので停止しました（無限ループの可能性）".to_owned()
        }
        EvalAltResult::ErrorRuntime(value, _) => value.to_string(),
        _ => {
            let mut err = err;
            let _ = err.take_position();
            format!("スクリプトのエラー: {err}")
        }
    };
    MacroError {
        message,
        line: pos.line(),
        col: pos.position(),
    }
}

/// 構文を確かめる（保存時）。
pub(crate) fn check(script: &str) -> Result<(), MacroError> {
    new_engine(&Limits::default())
        .compile(script)
        .map(|_| ())
        .map_err(|e| to_error(EvalAltResult::from(e), false))
}

/// 実行する（実行スレッドで呼ぶ）。
pub(crate) fn run(
    script: &str,
    link: Link,
    limits: &Limits,
    stop: Arc<AtomicBool>,
) -> Result<(), MacroError> {
    let mut engine = new_engine(limits);
    let link = Rc::new(link);
    register_api(&mut engine, &link);
    let print_link = Rc::clone(&link);
    engine.on_print(move |text| print_link.print(text));
    let progress_stop = Arc::clone(&stop);
    engine.on_progress(move |_| {
        progress_stop
            .load(Ordering::Relaxed)
            .then_some(Dynamic::UNIT)
    });
    let mut scope = Scope::new();
    scope.push_constant("editor", EditorObject);
    scope.push_constant("vz", VzObject);
    engine
        .run_with_scope(&mut scope, script)
        .map_err(|e| to_error(*e, stop.load(Ordering::Relaxed)))
}
