use std::collections::BTreeSet;

use hegel::TestCase;
use hegel::generators::{self as gs, Generator, PrintableGenerator};
use rhai::{Engine, Scope};
use serde_json::json;

use super::*;

fn engine() -> Engine {
    let mut engine = Engine::new();
    engine.register_static_module(NAMESPACE, module().into());
    engine
}

fn eval(script: &str, bindings: &[(&str, Value)]) -> Value {
    let mut scope = Scope::new();
    for (name, value) in bindings {
        scope.push_dynamic(*name, json_to_rhai(value, "").unwrap());
    }

    let result = engine()
        .eval_with_scope::<Dynamic>(&mut scope, script)
        .unwrap();

    rhai_to_json(&result).unwrap()
}

fn caught(script: &str, bindings: &[(&str, Value)]) -> Value {
    eval(
        &format!("let caught = (); try {{ {script}; }} catch (error) {{ caught = error; }} caught"),
        bindings,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    String,
    Integer,
    Boolean,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Integer => "integer",
            Self::Boolean => "boolean",
        }
    }

    fn sample(self) -> Value {
        match self {
            Self::String => json!("text"),
            Self::Integer => json!(7),
            Self::Boolean => json!(true),
        }
    }
}

fn kind(tc: &TestCase) -> Kind {
    tc.draw(gs::sampled_from(vec![
        Kind::String,
        Kind::Integer,
        Kind::Boolean,
    ]))
}

#[derive(Debug, Clone)]
struct Field {
    declared: Kind,
    required: bool,
    present: Option<Kind>,
}

fn field(tc: &TestCase) -> Field {
    Field {
        declared: kind(tc),
        required: tc.draw(gs::booleans()),
        present: tc.draw(gs::booleans()).then(|| kind(tc)),
    }
}

const NAMES: [&str; 3] = ["alpha", "beta", "gamma"];

fn schema_and_value(fields: &[Field]) -> (Value, Value) {
    let mut properties = serde_json::Map::new();
    let mut required = Vec::new();
    let mut value = serde_json::Map::new();

    for (name, field) in NAMES.iter().zip(fields) {
        properties.insert((*name).to_owned(), json!({ "type": field.declared.name() }));

        if field.required {
            required.push(json!(name));
        }

        if let Some(present) = field.present {
            value.insert((*name).to_owned(), present.sample());
        }
    }

    let schema = json!({ "type": "object", "properties": properties, "required": required });

    (schema, Value::Object(value))
}

fn expected_paths(fields: &[Field]) -> BTreeSet<String> {
    NAMES
        .iter()
        .zip(fields)
        .filter_map(|(name, field)| match field.present {
            None if field.required => Some(String::new()),
            Some(present) if present != field.declared => Some(format!("/{name}")),
            None | Some(_) => None,
        })
        .collect()
}

fn json_value() -> impl PrintableGenerator<Value> {
    let leaf = hegel::one_of!(
        gs::just(Value::Null),
        gs::booleans().map(Value::from),
        gs::integers::<i64>().map(Value::from),
        // Printable text, as Proptest's arbitrary strings were.
        gs::text()
            .exclude_categories(&["C"])
            .max_size(32)
            .map(Value::from),
    );

    gs::recursive(leaf, |inner| {
        hegel::one_of!(
            gs::vecs(inner.clone()).max_size(3).map(Value::Array),
            gs::btree_maps(gs::from_regex("[a-z_]{1,6}"), inner)
                .max_size(3)
                .map(|fields| Value::Object(fields.into_iter().collect())),
        )
    })
    .max_depth(3)
    .max_leaves(24)
}

#[hegel::test(test_cases = 256)]
fn validate_reports_exactly_the_paths_a_simple_schema_model_rejects(tc: hegel::TestCase) {
    let fields: Vec<Field> = NAMES.iter().map(|_| field(&tc)).collect();
    tc.note(&format!("{fields:?}"));

    let (schema, value) = schema_and_value(&fields);
    let bindings = [("value", value), ("schema", schema)];

    let report = eval("vtb::json::validate(value, schema)", &bindings);
    let again = eval("vtb::json::validate(value, schema)", &bindings);
    let expected = expected_paths(&fields);

    let errors = report["errors"].as_array().unwrap();
    let paths: BTreeSet<String> = errors
        .iter()
        .map(|error| error["path"].as_str().unwrap().to_owned())
        .collect();
    let ordered: Vec<(&str, &str)> = errors
        .iter()
        .map(|error| {
            (
                error["path"].as_str().unwrap(),
                error["message"].as_str().unwrap(),
            )
        })
        .collect();

    assert_eq!(&report, &again);
    assert_eq!(report["ok"].as_bool().unwrap(), expected.is_empty());
    assert_eq!(paths, expected);
    assert!(ordered.windows(2).all(|pair| pair[0] < pair[1]));

    for (name, field) in NAMES.iter().zip(&fields) {
        if field.required && field.present.is_none() {
            assert!(
                ordered
                    .iter()
                    .any(|(path, message)| path.is_empty() && message.contains(name))
            );
        }
    }
}

#[hegel::test(test_cases = 256)]
fn extract_reads_raw_json_and_the_last_fenced_block_in_prose(tc: hegel::TestCase) {
    let value = tc.draw(json_value());

    let raw = format!("  {}\n", serde_json::to_string(&value).unwrap());
    let prose = format!(
        "An example first:\n```json\n{{\"decoy\": true}}\n```\nThe answer:\n```JSON\n{}\n```\nDone.",
        serde_json::to_string_pretty(&value).unwrap()
    );

    for text in [raw, prose] {
        let extracted = eval("vtb::json::extract(text)", &[("text", json!(text))]);
        assert_eq!(&extracted, &value);
    }
}

#[test]
fn extract_rejects_text_without_json_as_invalid() {
    for text in [
        "",
        "The build passed.",
        "```\n{\"bare\": true}\n```",
        "```json\n{\"unterminated\": \n```",
        "18446744073709551615",
    ] {
        let error = caught("vtb::json::extract(text)", &[("text", json!(text))]);

        assert_eq!(error["kind"], "invalid", "{text:?}: {error}");
        assert_eq!(error["function"], "vtb::json::extract", "{text:?}");
    }

    assert_eq!(caught("vtb::json::extract(42)", &[])["kind"], "invalid");
}

#[test]
fn validate_rejects_bad_schemas_non_json_values_and_oversized_input() {
    let oversized_schema = json!({ "description": "x".repeat(MAX_SCHEMA_BYTES) });

    for (script, bindings) in [
        ("vtb::json::validate(#{}, #{ type: 42 })", vec![]),
        ("vtb::json::validate(#{ f: Fn(\"helper\") }, #{})", vec![]),
        ("vtb::json::validate(#{}, \"not a schema\")", vec![]),
        (
            "vtb::json::validate(#{}, schema)",
            vec![("schema", oversized_schema)],
        ),
    ] {
        let error = caught(script, &bindings);

        assert_eq!(error["kind"], "invalid", "{script}: {error}");
        assert_eq!(error["function"], "vtb::json::validate", "{script}");
    }
}

#[test]
fn validate_points_at_nested_failures() {
    let report = eval(
        r#"vtb::json::validate(#{ items: [1, "two", 3] }, #{ type: "object", properties: #{ items: #{ type: "array", items: #{ type: "integer" } } } })"#,
        &[],
    );

    assert_eq!(report["ok"], false);
    assert_eq!(report["errors"][0]["path"], "/items/1");
    assert_eq!(report["errors"].as_array().unwrap().len(), 1);
}

#[test]
fn the_documented_validate_and_truncate_examples_report_what_the_guide_says() {
    const DOC: &str =
        include_str!("../../../../../docs/agent-context/workflows/steps/execute/json-text.md");
    let examples: Vec<&str> = DOC
        .split("```rhai\n")
        .skip(1)
        .filter_map(|rest| rest.split("```").next())
        .collect();

    let mut engine = engine();
    engine.register_static_module(
        super::super::text::NAMESPACE,
        super::super::text::module().into(),
    );

    let report = rhai_to_json(
        &engine
            .eval::<Dynamic>(&format!("{}\nreport", examples[0]))
            .unwrap(),
    )
    .unwrap();
    let paths: Vec<&str> = report["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| error["path"].as_str().unwrap())
        .collect();
    assert_eq!(report["ok"], false);
    assert_eq!(paths, ["/notes/1", "/verdict"]);

    let cut = rhai_to_json(
        &engine
            .eval::<Dynamic>(&format!("{}\ncut", examples[2]))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(cut, json!({ "text": "naïve ", "cut_short": true }));
}
