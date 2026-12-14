//! The schemas this server publishes, trimmed to what a model needs from them.
//!
//! Every tool publishes an `outputSchema`, so a host knows the shape of an answer before
//! it asks for one. That is a real feature, and it is also the largest fixed cost in the
//! whole server: nine schemas come to about ten kilobytes, charged to every session before
//! a single tool runs, against about seven kilobytes for every answer the server can give.
//!
//! So the schemas are generated here rather than left to rmcp's default, which is the same
//! generator set up for general use rather than for a context window. Three things go:
//!
//! - `$schema`, which names a dialect the host already knows it is speaking.
//! - `format`, which schemars fills in with values such as `uint64` and `double` that are
//!   not JSON Schema formats at all. A model reading the schema learns nothing from them
//!   that `type` does not already say.
//! - `$defs` and the `$ref`s into them, for types used once: the indirection costs more
//!   than the type it points at.
//!
//! What stays is every assertion: the types, the required fields, the bounds. A schema that
//! describes the answer is worth its bytes; a schema that decorates it is not.

use std::collections::BTreeSet;
use std::sync::Arc;

use rmcp::model::JsonObject;
use schemars::{JsonSchema, generate::SchemaSettings, transform::RestrictFormats};

/// The schema for an answer, as `tools/list` should carry it.
///
/// Built for the serialize contract, which is what an answer is: serde writes an `Option`
/// field whether or not it holds a value, so the schema requires it. The top-level `title`
/// and `description` are dropped, as rmcp drops them from the schemas it generates itself.
pub fn output_schema_for<T: JsonSchema>() -> Arc<JsonObject> {
    let mut formats = RestrictFormats::default();
    // Left on, this reads `$schema` to decide which formats are standard, and a schema
    // without one would keep all of them.
    formats.infer_from_meta_schema = false;
    formats.allowed_formats = BTreeSet::new();

    let settings = SchemaSettings::draft2020_12()
        .for_serialize()
        .with_transform(formats)
        .with(|settings| {
            settings.meta_schema = None;
            settings.inline_subschemas = true;
        });

    let schema = settings.into_generator().into_root_schema_for::<T>();
    let serde_json::Value::Object(mut object) =
        serde_json::to_value(schema).expect("a schema always serializes")
    else {
        panic!("a root schema is an object");
    };
    object.remove("title");
    object.remove("description");
    Arc::new(object)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Batteries, TopProcesses, meminfo::Memory};

    /// Every key anywhere in a schema, so a test can say what must not appear in one.
    fn keys(value: &serde_json::Value, out: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, child) in map {
                    out.push(key.clone());
                    keys(child, out);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    keys(item, out);
                }
            }
            _ => {}
        }
    }

    fn keys_of<T: JsonSchema>() -> Vec<String> {
        let schema = output_schema_for::<T>();
        let mut out = Vec::new();
        keys(&serde_json::Value::Object((*schema).clone()), &mut out);
        out
    }

    fn len_of<T: JsonSchema>() -> usize {
        serde_json::to_vec(&*output_schema_for::<T>())
            .expect("serializes")
            .len()
    }

    #[test]
    fn carries_no_dialect_and_no_refs() {
        let keys = keys_of::<TopProcesses>();
        for unwanted in ["$schema", "$defs", "$ref"] {
            assert!(
                !keys.iter().any(|key| key == unwanted),
                "{unwanted} is still in the schema"
            );
        }
    }

    #[test]
    fn carries_no_format_annotations() {
        let keys = keys_of::<Batteries>();
        assert!(
            !keys.iter().any(|key| key == "format"),
            "a format annotation survived"
        );
    }

    #[test]
    fn keeps_the_assertions() {
        let schema = output_schema_for::<Memory>();
        let properties = schema
            .get("properties")
            .and_then(|properties| properties.as_object())
            .expect("the answer is an object with properties");
        let total = properties
            .get("total_bytes")
            .expect("total_bytes is described");
        assert_eq!(total.get("type"), Some(&serde_json::json!("integer")));
        // A bound is an assertion, so it stays where a format annotation would not.
        assert_eq!(total.get("minimum"), Some(&serde_json::json!(0)));
        assert!(
            schema.get("required").is_some(),
            "the required list is part of the shape"
        );
    }

    #[test]
    fn drops_the_wrapper_title_and_description() {
        let schema = output_schema_for::<Memory>();
        assert!(!schema.contains_key("title"));
        assert!(!schema.contains_key("description"));
    }

    #[test]
    fn is_smaller_than_the_schema_rmcp_would_generate() {
        let lean = len_of::<Batteries>();
        let default = rmcp::handler::server::tool::schema_for_output::<Batteries>();
        let default = serde_json::to_vec(&*default).expect("serializes").len();
        assert!(
            lean < default,
            "the lean schema is {lean} bytes against {default} for rmcp's default"
        );
    }
}
