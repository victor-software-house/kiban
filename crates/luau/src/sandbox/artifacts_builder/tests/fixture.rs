use std::{env, fs, path::PathBuf, process};

use kiban_core::{error::KibanError, pack::BuiltinPackSource, plan::Plan};

use crate::sandbox::evaluate_plan;

pub(super) fn eval_luau(name: &str, luau: &str) -> Result<Plan, KibanError> {
    let dir = env::temp_dir().join(format!("kiban-luau-artifacts-{}-{name}", process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join(".kiban")).expect("create .kiban dir");
    fs::write(dir.join(".kiban/init.luau"), luau).expect("write init.luau");
    let res = evaluate_plan(&dir, &BuiltinPackSource);
    let _ = fs::remove_dir_all(PathBuf::from(&dir));
    res
}
