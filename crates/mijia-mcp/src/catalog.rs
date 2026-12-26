use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
};

use jsonschema::Validator;
use mijia_rules::language::{self, Language};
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

// Only schema descriptions and tool labels are translatable. Preserve enum values,
// IDs, patterns and every other field byte-for-byte in the original contract.
fn translate_fields(schema: &mut Value, fields: &Value) {
    match schema {
        Value::Object(object) => {
            for (key, value) in object {
                if key == "description"
                    && let Some(text) = value.as_str()
                    && let Some(label) = fields.get(text)
                {
                    *value = label.clone();
                } else {
                    translate_fields(value, fields);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                translate_fields(item, fields);
            }
        }
        _ => {}
    }
}

fn compile(language: Language) -> Result<Catalog, ErrorData> {
    let broken = || ErrorData::internal_error("Invalid embedded tool schemas", None);
    let mut catalog: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/mcp/catalog.json"))
            .map_err(|_| broken())?;
    if language == Language::English {
        let dictionary: Value =
            serde_json::from_str(include_str!("../../../src/i18n/mcp-catalog.json"))
                .map_err(|_| broken())?;
        for tool in catalog["tools"].as_array_mut().ok_or_else(broken)? {
            let name = tool["name"].as_str().ok_or_else(broken)?;
            let labels = dictionary["tools"].get(name).ok_or_else(broken)?;
            for key in ["title", "description"] {
                tool[key] = labels
                    .get(key)
                    .filter(|v| v.is_string())
                    .ok_or_else(broken)?
                    .clone();
            }
            for key in ["inputSchema", "outputSchema"] {
                translate_fields(&mut tool[key], &dictionary["fields"]);
            }
        }
    }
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
        .get_or_init(|| compile(language::current()))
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn english_contract_covers_all_tools_and_arguments() {
        let en = compile(Language::English).unwrap();
        let zh = compile(Language::Chinese).unwrap();
        assert_eq!(en.tools.len(), 32);
        for (item, original) in en.tools.iter().zip(zh.tools.iter()) {
            assert_eq!(item.name, original.name);
            let serialized = serde_json::to_string(item).unwrap();
            assert!(
                !serialized.chars().any(|ch| ('一'..='鿿').contains(&ch)),
                "incomplete translation for {}",
                item.name
            );
            assert_ne!(item.description, original.description);
            assert_eq!(item.annotations, original.annotations);
        }
    }
}
