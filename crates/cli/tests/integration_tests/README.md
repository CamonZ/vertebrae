# Vertebrae CLI Integration Tests

This directory contains the integration test framework for the Vertebrae CLI, designed to test CLI command execution against the typed client.

## Overview

The integration tests verify that CLI commands work correctly with Sacrum operations, covering:

- **Lifecycle Management**: Task creation, updates, deletion, and status transitions
- **Querying**: Listing tasks, filtering, showing details, tree display
- **Relationships**: Parent-child hierarchies, task dependencies, path finding
- **Sections**: Implementation steps, constraints, testing criteria, code references
- **Workflows**: Workflow creation, assignment, step navigation
- **Error Handling**: Input validation, not-found errors, constraint violations

## Fixtures

The CLI and GUI use the [same in-memory fixture](../../../sacrum-client/src/test_support.rs) through their development dependency on the Sacrum client. Each call to `mock_services()` starts with isolated state. Use `mock_services_with_seeder()` when a scenario needs known workflow IDs. Use `record_steps()` to verify that invalid commands fail before attempting a mutation.

GraphQL request and response tests use the real client against a local HTTP server in [sacrum-client](../../../sacrum-client/src).

## Running Tests

### Run all integration tests

```bash
cargo test --test integration_tests
```

### Run specific test module

```bash
# Lifecycle tests only
cargo test --test integration_tests basic_tests::lifecycle_tests::

# Relationship tests only
cargo test --test integration_tests relationship_tests::
```

### Run with detailed output

```bash
cargo test --test integration_tests -- --nocapture --test-threads=1
```

### Run with backtrace

```bash
RUST_BACKTRACE=1 cargo test --test integration_tests
```
