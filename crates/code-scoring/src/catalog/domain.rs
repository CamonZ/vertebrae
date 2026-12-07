//! Domain probes: concurrency, resilience, types, architecture and
//! distributed systems.
use super::{smell, Probe};

pub(super) const CONCURRENCY: &[Probe] = &[
    smell(
        "cc_lock_held_across_io_or_await",
        "lock held across I/O or await",
        "A lock stays held while performing I/O or awaiting.",
        &[
            "Is the guard alive across an await point or blocking call?",
            "Could another task deadlock or stall waiting on it?",
        ],
        "Copy what you need, release the lock, then do the I/O.",
    ),
    smell(
        "cc_check_then_act_race",
        "check-then-act race",
        "State is checked and then acted on without holding it stable.",
        &[
            "Can the state change between the check and the action?",
            "Who else writes it concurrently?",
        ],
        "Make the check and the action one atomic operation.",
    ),
    smell(
        "cc_unbounded_fan_out",
        "unbounded fan-out",
        "Work is spawned for every item without a limit.",
        &[
            "How many tasks can a large input create?",
            "What happens to memory and downstream services under load?",
        ],
        "Bound concurrency with a semaphore, pool or buffered stream.",
    ),
    smell(
        "cc_fire_and_forget_task",
        "fire-and-forget task",
        "A task is spawned and never awaited or supervised.",
        &[
            "Who sees the task's errors?",
            "Is it cancelled when its owner goes away?",
        ],
        "Keep the handle, await or supervise it, and tie its lifetime to an owner.",
    ),
    smell(
        "cc_blocking_in_async_runtime",
        "blocking in async code",
        "Blocking work runs on an async executor thread.",
        &[
            "Does this call block on I/O, locks or heavy CPU?",
            "Could it starve other tasks on the runtime?",
        ],
        "Move blocking work to a blocking pool or use the async equivalent.",
    ),
    smell(
        "cc_unbounded_queue_or_channel",
        "unbounded queue",
        "A queue or channel can grow without limit.",
        &[
            "Can producers outpace consumers?",
            "What bounds memory if they do?",
        ],
        "Use a bounded channel and decide how to apply backpressure.",
    ),
    smell(
        "cc_actor_bottleneck_slow_io",
        "actor bottleneck",
        "An actor or single owner performs slow I/O inline.",
        &[
            "Do other messages wait while this I/O runs?",
            "Is the actor on the hot path for many callers?",
        ],
        "Offload slow work from the actor and keep its loop responsive.",
    ),
];

pub(super) const RESILIENCE: &[Probe] = &[
    smell(
        "ro_swallowed_error",
        "swallowed error",
        "An error is caught and silently ignored.",
        &[
            "Does anyone learn that the operation failed?",
            "Is the ignored failure truly harmless?",
        ],
        "Handle, report or propagate the error; log it with context if it is ignored on purpose.",
    ),
    smell(
        "ro_context_free_error_or_log",
        "error lacks context",
        "Errors or logs lack the context needed to diagnose them.",
        &[
            "Would an operator know which operation and input failed?",
            "Are identifiers and causes included?",
        ],
        "Attach operation, identifiers and the cause to the error or log.",
    ),
    smell(
        "ro_n_plus_one_io",
        "N+1 I/O",
        "I/O happens once per item inside a loop.",
        &[
            "How many round trips does a large input cause?",
            "Is there a batch API?",
        ],
        "Batch the I/O or load everything needed up front.",
    ),
    smell(
        "ro_unbounded_eager_loading",
        "unbounded eager loading",
        "Data is loaded fully into memory without a limit.",
        &[
            "How large can the input grow?",
            "Is all of it needed at once?",
        ],
        "Paginate, stream or cap what is loaded.",
    ),
    smell(
        "ro_resource_leak_risk",
        "resource leak risk",
        "A resource may not be released on every path.",
        &[
            "Is the resource released on error and early-return paths?",
            "Who owns its cleanup?",
        ],
        "Tie cleanup to ownership (RAII, `finally`, `using`, defer).",
    ),
    smell(
        "ro_assertion_vs_error_confusion",
        "assertion used for errors",
        "Assertions guard conditions that can fail in normal operation.",
        &[
            "Can this condition be false for valid inputs or environments?",
            "Are assertions disabled in some builds?",
        ],
        "Return an error for expected failures; assert only invariants.",
    ),
];

pub(super) const TYPES: &[Probe] = &[
    smell(
        "td_parallel_booleans_or_nullable_state",
        "parallel flags or nullable state",
        "Several booleans or nullable fields encode one state.",
        &[
            "Which combinations are invalid, and can they occur?",
            "Do callers check the flags consistently?",
        ],
        "Model the states as one enum or discriminated union.",
    ),
    smell(
        "td_primitive_obsession",
        "primitive obsession",
        "Domain concepts are passed as raw strings or numbers.",
        &[
            "Could two values of the same primitive type be swapped by mistake?",
            "Is validation repeated wherever the value is used?",
        ],
        "Introduce a small domain type that validates on construction.",
    ),
    smell(
        "td_data_clumps",
        "data clumps",
        "The same group of values travels together.",
        &[
            "Do these values always appear together?",
            "Do they share invariants?",
        ],
        "Group them into one named type.",
    ),
    smell(
        "td_feature_envy",
        "feature envy",
        "Code works mostly with another type's data.",
        &[
            "Does this logic belong with the data it reads?",
            "Would moving it shrink the interface?",
        ],
        "Move the behaviour to the type that owns the data.",
    ),
    smell(
        "td_patternitis_speculative_abstraction",
        "speculative abstraction",
        "Abstractions exist for variation that is not present.",
        &[
            "How many real implementations does the abstraction have?",
            "Does deleting it move meaningful work into callers?",
        ],
        "Inline the abstraction until real variation appears.",
    ),
    smell(
        "td_revalidating_internal_precondition",
        "revalidates internal preconditions",
        "Internal code re-checks what was already validated.",
        &[
            "Where was the value validated first?",
            "Could a type carry the proof instead?",
        ],
        "Validate once at the boundary and pass a validated type inward.",
    ),
];

pub(super) const ARCHITECTURE: &[Probe] = &[
    smell(
        "arch_dependency_rule_violation",
        "dependency rule violation",
        "Inner policy code depends on outer infrastructure.",
        &[
            "Does domain or core code import a framework, transport or storage module?",
            "Which side owns the policy?",
        ],
        "Point the dependency inward: let the policy define an interface the infrastructure implements.",
    ),
    smell(
        "arch_anemic_domain_model",
        "anemic domain model",
        "Domain types hold data while services hold all the rules.",
        &[
            "Do invariants live outside the type they protect?",
            "Can callers put the type in an invalid state?",
        ],
        "Move rules onto the domain types that own the data.",
    ),
    smell(
        "arch_domain_leaks_persistence_or_wire",
        "domain leaks persistence or wire details",
        "Domain code knows about storage or wire formats.",
        &[
            "Do domain types carry database or serialization concerns?",
            "Would a schema change ripple into the domain?",
        ],
        "Translate between domain and persistence or wire models at the boundary.",
    ),
    smell(
        "arch_mixed_io_and_domain_branching",
        "I/O mixed with domain decisions",
        "I/O and domain decisions are interleaved.",
        &[
            "Can the decision logic be tested without I/O?",
            "Are side effects scattered through the branches?",
        ],
        "Separate a pure decision step from the I/O that executes it.",
    ),
    smell(
        "arch_state_mutation_before_validation",
        "mutates before validating",
        "State changes before the input is fully validated.",
        &[
            "What state remains if validation fails halfway?",
            "Can a partial update be observed?",
        ],
        "Validate first, then apply the change atomically.",
    ),
    smell(
        "arch_missing_causation_correlation",
        "missing causation or correlation IDs",
        "Events or messages lack IDs linking cause and effect.",
        &[
            "Can you trace this event back to the request that caused it?",
            "Are IDs propagated across boundaries?",
        ],
        "Carry correlation and causation IDs through messages and logs.",
    ),
];

pub(super) const DISTRIBUTED: &[Probe] = &[
    smell(
        "ds_non_idempotent_retry_or_handler",
        "non-idempotent retry",
        "A retried operation or handler is not idempotent.",
        &[
            "What happens if the same message or request arrives twice?",
            "Is there a deduplication key?",
        ],
        "Make the operation idempotent or deduplicate by a stable key.",
    ),
    smell(
        "ds_missing_timeout_or_deadline",
        "missing timeout",
        "A remote call or wait has no timeout or deadline.",
        &[
            "Can this wait forever if the other side stalls?",
            "Is a deadline propagated from the caller?",
        ],
        "Add a timeout or propagate the caller's deadline.",
    ),
    smell(
        "ds_blocking_init_or_startup",
        "blocking startup",
        "Startup or initialization blocks on slow or remote work.",
        &[
            "Can the process start if the dependency is slow or down?",
            "Does a supervisor time out waiting for init?",
        ],
        "Start fast and load slow dependencies asynchronously.",
    ),
    smell(
        "ds_unsupervised_or_unlinked_process",
        "unsupervised process",
        "A process or task runs without supervision or linking.",
        &[
            "Who restarts it if it crashes?",
            "Does its owner learn about failures?",
        ],
        "Run it under a supervisor or link it to its owner.",
    ),
    smell(
        "ds_partial_failure_inconsistent_state",
        "partial failure leaves inconsistent state",
        "A multi-step operation can fail halfway and leave state inconsistent.",
        &[
            "Which steps have committed if a later one fails?",
            "Is there compensation or a transaction?",
        ],
        "Use a transaction, an outbox or compensating actions.",
    ),
];
