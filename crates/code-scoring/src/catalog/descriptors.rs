//! Orientation descriptors (what code is and does) and block flags.
use super::{descriptor, smell, Probe};

pub(super) const FORM: &[Probe] = &[
    descriptor(
        "data_shape",
        "data shape",
        "Declares types, records or structures that hold data.",
    ),
    descriptor(
        "constants_and_config",
        "constants and config",
        "Defines constants, settings or configuration values.",
    ),
    descriptor(
        "checks",
        "checks",
        "Validates input or guards a precondition.",
    ),
    descriptor(
        "conversion",
        "conversion",
        "Converts, parses or formats data between representations.",
    ),
    descriptor(
        "rules_and_computation",
        "rules and computation",
        "Computes a result or applies a business or domain rule.",
    ),
    descriptor(
        "state_change",
        "state change",
        "Mutates state: assigns fields, updates stores or records.",
    ),
    descriptor(
        "outside_boundary",
        "outside boundary",
        "Talks to something outside the process: I/O, network, OS or a library boundary.",
    ),
    descriptor(
        "wiring",
        "wiring",
        "Connects components: construction, registration, routing or dependency setup.",
    ),
    descriptor(
        "presentation",
        "presentation",
        "Renders or lays out what a user sees.",
    ),
    descriptor("test", "test", "Test code: setup, actions and assertions."),
];

pub(super) const SUBJECT: &[Probe] = &[
    descriptor(
        "background_jobs",
        "background jobs",
        "Scheduled, queued or long-running background work.",
    ),
    descriptor(
        "web_serving",
        "web serving",
        "HTTP handlers, routes and web server concerns.",
    ),
    descriptor(
        "command_line",
        "command line",
        "Command-line parsing and terminal interaction.",
    ),
    descriptor(
        "user_interface",
        "user interface",
        "Interactive UI components and their state.",
    ),
    descriptor(
        "storage",
        "storage",
        "Databases, files, caches and persistence.",
    ),
    descriptor(
        "messaging",
        "messaging",
        "Queues, events, pub/sub and message passing.",
    ),
    descriptor(
        "network_protocols",
        "network protocols",
        "Wire protocols, sockets and transport clients.",
    ),
    descriptor(
        "access_control",
        "access control",
        "Authentication, authorization and permissions.",
    ),
    descriptor("analytics", "analytics", "Metrics, tracking and reporting."),
    descriptor(
        "data_processing",
        "data processing",
        "Transforming, aggregating or pipelining data.",
    ),
    descriptor(
        "ml_and_ai",
        "ML and AI",
        "Models, inference, prompts and training.",
    ),
    descriptor(
        "runtime_and_concurrency",
        "runtime and concurrency",
        "Tasks, threads, actors and scheduling.",
    ),
    descriptor(
        "platform_integration",
        "platform integration",
        "Operating system, desktop shell or platform APIs.",
    ),
    descriptor(
        "language_tooling",
        "language tooling",
        "Parsers, compilers, linters and code analysis.",
    ),
    descriptor(
        "build_and_delivery",
        "build and delivery",
        "Builds, packaging, CI and release.",
    ),
    descriptor(
        "business_domain",
        "business domain",
        "Rules and entities of the product's domain.",
    ),
    descriptor(
        "general_utility",
        "general utility",
        "Reusable helpers without a specific subject.",
    ),
    descriptor(
        "infrastructure",
        "infrastructure",
        "Deployment, provisioning and environment setup.",
    ),
    descriptor(
        "hardware_and_devices",
        "hardware and devices",
        "Devices, drivers and hardware access.",
    ),
    descriptor(
        "graphics_and_rendering",
        "graphics and rendering",
        "Drawing, graphics pipelines and visual rendering.",
    ),
    descriptor(
        "none",
        "no clear subject",
        "The model found no dominant subject.",
    ),
];

pub(super) const DOING: &[Probe] = &[
    descriptor(
        "new_behaviour",
        "new behaviour",
        "Adds behaviour that did not exist before.",
    ),
    descriptor(
        "behaviour_change",
        "behaviour change",
        "Changes what existing code does.",
    ),
    descriptor("fix", "fix", "Corrects a defect."),
    descriptor(
        "shape_or_contract",
        "shape or contract",
        "Changes a type, signature or interface contract.",
    ),
    descriptor(
        "error_handling",
        "error handling",
        "Adds or changes how failures are handled.",
    ),
    descriptor(
        "migration",
        "migration",
        "Moves data or callers from one form to another.",
    ),
    descriptor(
        "call_site_update",
        "call-site update",
        "Updates callers after a change elsewhere.",
    ),
    descriptor("wiring", "wiring", "Connects or registers components."),
    descriptor(
        "refactor",
        "refactor",
        "Restructures code without changing behaviour.",
    ),
    descriptor("moved", "moved", "Moves code without changing it."),
    descriptor("removal", "removal", "Deletes code or behaviour."),
    descriptor(
        "configuration",
        "configuration",
        "Changes settings or configuration.",
    ),
    descriptor("test", "test", "Adds or changes tests."),
    descriptor(
        "docs_comments",
        "docs and comments",
        "Changes documentation or comments only.",
    ),
    descriptor("formatting", "formatting", "Changes layout or style only."),
    descriptor("generated", "generated", "Changes generated output."),
    descriptor("other", "other", "None of the other categories fits."),
];

/// What each [`IMPORTANCE`] label counts toward a hunk's expected importance.
pub(super) const IMPORTANCE_WEIGHTS: &[(&str, f32)] =
    &[("low", 0.0), ("medium", 0.5), ("high", 1.0)];

pub(super) const IMPORTANCE: &[Probe] = &[
    descriptor("low", "low importance", "Unlikely to need close review."),
    descriptor("medium", "medium importance", "Worth a normal review."),
    descriptor("high", "high importance", "Deserves close review."),
];

pub(super) const BLOCK_FLAGS: &[Probe] = &[
    smell(
        "generated",
        "generated code",
        "This block looks machine-generated: codegen output, bindings or bulk boilerplate.",
        &[
            "Is the file produced by a generator, and is the generator or its input also in this change?",
            "Was the output edited by hand where regeneration would overwrite it?",
        ],
        "Review the generator or its input instead, and regenerate rather than hand-edit the output.",
    ),
    smell(
        "example",
        "example code",
        "This block reads like sample or demo code rather than production logic.",
        &[
            "Does this code run in production paths, or only in docs, demos or fixtures?",
            "Are placeholder values, credentials or shortcuts left in place?",
        ],
        "Keep examples in docs, examples or test fixtures, and replace placeholders before shipping.",
    ),
];
