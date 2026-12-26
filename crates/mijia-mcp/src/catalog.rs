use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
};

use jsonschema::Validator;
use rmcp::{ErrorData, model::Tool};
use serde_json::Value;

pub(crate) struct Contract {
    pub definition: Tool,
    pub input: Validator,
    pub output: Validator,
    pub write: bool,
}

struct Catalog {
    entries: HashMap<String, Contract>,
    tools: Arc<[Tool]>,
}

fn compile() -> Result<Catalog, ErrorData> {
    let broken = || ErrorData::internal_error("Invalid embedded tool schemas", None);
    let catalog: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/mcp/catalog.json"))
            .map_err(|_| broken())?;
    let mut entries = HashMap::new();
    let mut tools = Vec::new();
    for def in catalog["tools"].as_array().ok_or_else(broken)? {
        let definition: Tool = serde_json::from_value(def.clone()).map_err(|_| broken())?;
        // Preserve the reviewed order across processes and transports.
        tools.push(definition.clone());
        let input = jsonschema::options()
            .should_validate_formats(false)
            .build(&def["inputSchema"])
            .map_err(|_| broken())?;
        let output = jsonschema::validator_for(&def["outputSchema"]).map_err(|_| broken())?;
        let write = def["annotations"]["readOnlyHint"] == false;
        if entries
            .insert(
                definition.name.to_string(),
                Contract {
                    definition,
                    input,
                    output,
                    write,
                },
            )
            .is_some()
        {
            return Err(broken());
        }
    }
    if entries.len() != 32 {
        return Err(broken());
    }
    Ok(Catalog {
        entries,
        tools: tools.into(),
    })
}

fn catalog() -> Result<&'static Catalog, ErrorData> {
    static DEFINITIONS: OnceLock<Result<Catalog, ErrorData>> = OnceLock::new();
    DEFINITIONS
        .get_or_init(compile)
        .as_ref()
        .map_err(Clone::clone)
}

pub(crate) fn contract(name: &str) -> Result<&'static Contract, ErrorData> {
    catalog()?
        .entries
        .get(name)
        .ok_or_else(|| ErrorData::invalid_params("Unknown tool", None))
}

pub(crate) fn tools() -> Result<Arc<[Tool]>, ErrorData> {
    Ok(catalog()?.tools.clone())
}
