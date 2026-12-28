//! Phase 1 Luau builder for `artifacts { ... }`.

#[cfg(test)]
mod tests;

use std::{cell::RefCell, collections::BTreeSet, rc::Rc};

use kiban_core::{error::KibanError, luau_api::phase1, plan::ArtifactsLayer};
use mlua::{Error as LuaError, Lua, Table, Value};

use super::builders::lua_value_to_json;
use crate::sandbox::PlanBuilder;

pub(super) fn bind_artifacts(
    lua: &Lua,
    state: &Rc<RefCell<PlanBuilder>>,
) -> Result<(), KibanError> {
    let st = Rc::clone(state);
    lua.globals()
        .set(
            phase1::ARTIFACTS,
            lua.create_function(move |_, tbl: Table| {
                let mut visited = BTreeSet::new();
                let json = lua_value_to_json(Value::Table(tbl), 0, &mut visited)?;
                let parsed = ArtifactsLayer::from_json(&json)
                    .and_then(|layer| layer.validate().map(|()| layer))
                    .map_err(|err| LuaError::RuntimeError(err.to_string()))?;
                st.borrow_mut().plan.artifacts.merge_from(&parsed);
                Ok(())
            })
            .map_err(|err| KibanError::luau(None, err.to_string()))?,
        )
        .map_err(|err| KibanError::luau(None, err.to_string()))
}
