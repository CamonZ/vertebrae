use serde_json::Value;

pub(crate) struct SchemaValidator(jsonschema::Validator);

impl SchemaValidator {
    pub fn compile(schema: &Value) -> Result<Self, String> {
        jsonschema::validator_for(schema)
            .map(Self)
            .map_err(|error| error.to_string())
    }

    pub fn validate(&self, value: &Value) -> Result<(), String> {
        self.0.validate(value).map_err(|error| error.to_string())
    }

    pub fn diagnostics(&self, value: &Value) -> Vec<String> {
        self.0
            .iter_errors(value)
            .take(20)
            .map(|error| format!("- at \"{}\": {error}", error.instance_path))
            .collect()
    }
}
