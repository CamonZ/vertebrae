use super::*;

// ============================================================================
// Task Query Commands
// ============================================================================

/// List tasks with optional filters
///
/// Returns a list of task summaries matching the filter criteria.
#[tauri::command]
#[specta::specta]
pub async fn list_tasks(
    state: State<'_, AppState>,
    filter: Option<TaskFilterOptions>,
    scope: Option<crate::events::ProjectScope>,
) -> Result<Vec<Task>, CommandError> {
    log::info!("list_tasks called with filter: {:?}", filter);
    let service = state.read_services(scope.as_ref()).await?;

    let db_filter: vertebrae_core::TaskFilter = filter.unwrap_or_default().into();
    match service.tasks().list_tasks_without_lookups(&db_filter).await {
        Ok(summaries) => {
            log::info!("list_tasks returned {} tasks", summaries.len());
            Ok(summaries)
        }
        Err(e) => {
            log::error!("list_tasks error: {:?}", e);
            Err(e.into())
        }
    }
}

/// List tasks that are ready to be worked on.
///
/// Mirrors `vtb ready`: the backend `list_ready` query returns tasks that are
/// not completed and have no incomplete blockers; archived tasks are filtered
/// out here, exactly as the CLI does.
#[tauri::command]
#[specta::specta]
pub async fn list_ready(state: State<'_, AppState>) -> Result<Vec<Task>, CommandError> {
    let service_guard = state.services.read().await;
    let service = service_guard
        .as_ref()
        .ok_or_else(CommandError::no_project_selected)?;

    match service.tasks().list_ready().await {
        Ok(mut tasks) => {
            tasks.retain(|t| !t.archived);
            log::info!("list_ready returned {} tasks", tasks.len());
            Ok(tasks)
        }
        Err(e) => {
            log::error!("list_ready error: {:?}", e);
            Err(e.into())
        }
    }
}

/// Get a single task by ID with its relations
///
/// Returns the full task details.
#[tauri::command]
#[specta::specta]
pub async fn get_task(
    state: State<'_, AppState>,
    id: String,
    scope: Option<crate::events::ProjectScope>,
) -> Result<Task, CommandError> {
    let service = state.read_services(scope.as_ref()).await?;

    let task = service
        .tasks()
        .get_task(crate::commands::parse_id(&id)?)
        .await?;

    if scope.as_ref().is_some_and(|scope| {
        task.project_id.map(|id| id.to_string()).as_ref() != Some(&scope.project_id)
    }) {
        return Err(CommandError::task_not_found(&id));
    }
    Ok(task)
}

// ============================================================================
// Task Relationship Commands
// ============================================================================

/// Set the parent task
///
/// Sets the parent of the given task. If the task already has a parent, it will be replaced.
/// Validates that both tasks exist.
#[tauri::command]
#[specta::specta]
pub async fn set_parent(
    state: State<'_, AppState>,
    scope: crate::events::ProjectScope,
    task_id: String,
    parent_id: String,
) -> Result<(), CommandError> {
    let service = state.read_services(Some(&scope)).await?;
    log::info!(
        "set_parent called with task_id: {}, parent_id: {}",
        task_id,
        parent_id
    );

    service
        .tasks()
        .set_parent(
            crate::commands::parse_id(&task_id)?,
            crate::commands::parse_id(&parent_id)?,
        )
        .await?;

    log::info!("Successfully set parent for task {}", task_id);
    Ok(())
}

/// Remove the parent task
///
/// Removes the parent relationship from the given task, making it a root task.
#[tauri::command]
#[specta::specta]
pub async fn remove_parent(
    state: State<'_, AppState>,
    scope: crate::events::ProjectScope,
    task_id: String,
) -> Result<(), CommandError> {
    let service = state.read_services(Some(&scope)).await?;
    log::info!("remove_parent called with task_id: {}", task_id);

    service
        .tasks()
        .remove_parent(crate::commands::parse_id(&task_id)?)
        .await?;

    log::info!("Successfully removed parent for task {}", task_id);
    Ok(())
}

/// Add a dependency relationship
///
/// Makes the given task depend on another task (the task is blocked by the dependency).
/// Validates that both tasks exist and that adding the dependency won't create a cycle.
#[tauri::command]
#[specta::specta]
pub async fn add_dependency(
    state: State<'_, AppState>,
    scope: crate::events::ProjectScope,
    task_id: String,
    depends_on_id: String,
) -> Result<(), CommandError> {
    let service = state.read_services(Some(&scope)).await?;
    log::info!(
        "add_dependency called with task_id: {}, depends_on_id: {}",
        task_id,
        depends_on_id
    );

    service
        .tasks()
        .add_dependency(
            crate::commands::parse_id(&task_id)?,
            crate::commands::parse_id(&depends_on_id)?,
        )
        .await?;

    log::info!("Successfully added dependency for task {}", task_id);
    Ok(())
}

/// Remove a dependency relationship
///
/// Removes a dependency from the given task (the task is no longer blocked by this dependency).
#[tauri::command]
#[specta::specta]
pub async fn remove_dependency(
    state: State<'_, AppState>,
    scope: crate::events::ProjectScope,
    task_id: String,
    depends_on_id: String,
) -> Result<(), CommandError> {
    let service = state.read_services(Some(&scope)).await?;
    log::info!(
        "remove_dependency called with task_id: {}, depends_on_id: {}",
        task_id,
        depends_on_id
    );

    service
        .tasks()
        .remove_dependency(
            crate::commands::parse_id(&task_id)?,
            crate::commands::parse_id(&depends_on_id)?,
        )
        .await?;

    log::info!("Successfully removed dependency for task {}", task_id);
    Ok(())
}

/// Replace the full dependency set for a task
///
/// Saves picker changes atomically instead of issuing one mutation per add/remove.
#[tauri::command]
#[specta::specta]
pub async fn sync_dependencies(
    state: State<'_, AppState>,
    scope: crate::events::ProjectScope,
    task_id: String,
    depends_on_ids: Vec<String>,
) -> Result<(), CommandError> {
    let service = state.read_services(Some(&scope)).await?;
    log::info!(
        "sync_dependencies called with task_id: {}, {} dependencies",
        task_id,
        depends_on_ids.len()
    );

    service
        .tasks()
        .sync_dependencies(
            crate::commands::parse_id(&task_id)?,
            &crate::commands::parse_ids(&depends_on_ids)?,
        )
        .await?;

    log::info!("Successfully synced dependencies for task {}", task_id);
    Ok(())
}

// ============================================================================
// Task Mutation Commands (Create, Update, Assign Workflow)
// ============================================================================

/// Create a new task with the given title, optional description, level, and parent task
///
/// Returns the ID of the newly created task.
/// Validates that parent task exists if specified.
#[tauri::command]
#[specta::specta]
#[expect(
    clippy::too_many_arguments,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub async fn create_task(
    state: State<'_, AppState>,
    scope: crate::events::ProjectScope,
    title: String,
    description: Option<String>,
    level: Option<String>,
    parent_id: Option<String>,
) -> Result<String, CommandError> {
    let service = state.read_services(Some(&scope)).await?;
    log::info!(
        "create_task called with title: '{}', parent: {:?}",
        title,
        parent_id
    );

    // Parse level if provided
    let parsed_level = if let Some(level_str) = level {
        match level_str.to_lowercase().as_str() {
            "epic" => Some(vertebrae_core::Level::Epic),
            "ticket" => Some(vertebrae_core::Level::Ticket),
            "task" => Some(vertebrae_core::Level::Task),
            _ => {
                return Err(CommandError {
                    message: format!("Invalid level: {}", level_str),
                })
            }
        }
    } else {
        None
    };

    // Build creation options
    let mut options = vertebrae_core::CreateTaskOptions::new(title);
    if let Some(desc) = description {
        options = options.with_description(desc);
    }
    if let Some(lv) = parsed_level {
        options = options.with_level(lv);
    }
    if let Some(parent) = parent_id {
        options.parent_id = Some(crate::commands::parse_id(&parent)?);
    }

    let task_id = service.tasks().create_task(options).await?;
    log::info!("Successfully created task with ID: {}", task_id);
    Ok(task_id.to_string())
}

/// Update a task with multiple fields
///
/// Specify only the fields you want to update. Omitted fields remain unchanged.
#[tauri::command]
#[specta::specta]
pub async fn update_task(
    state: State<'_, AppState>,
    scope: crate::events::ProjectScope,
    task_id: String,
    options: crate::types::UpdateTaskOptions,
) -> Result<(), CommandError> {
    let service = state.read_services(Some(&scope)).await?;
    log::info!(
        "update_task called with task_id: '{}', options: {:?}",
        task_id,
        options
    );

    // Build update options
    let mut update_opts = vertebrae_core::UpdateTaskOptions::new();

    if let Some(new_title) = options.title {
        update_opts = update_opts.with_title(new_title);
    }

    if let Some(new_desc) = options.description {
        update_opts.description = Some(new_desc);
    }

    if let Some(new_priority) = options.priority {
        update_opts.priority = Some(new_priority.map(|p| {
            match p.to_lowercase().as_str() {
                "high" => vertebrae_core::Priority::High,
                "medium" => vertebrae_core::Priority::Medium,
                "low" => vertebrae_core::Priority::Low,
                "critical" => vertebrae_core::Priority::Critical,
                _ => vertebrae_core::Priority::Medium, // Default to medium if invalid
            }
        }));
    }

    if let Some(new_level) = options.level {
        update_opts.level = Some(new_level);
    }

    if let Some(archived) = options.archived {
        update_opts.archived = Some(archived);
    }

    if let Some(new_worktree) = options.worktree {
        update_opts.worktree = Some(new_worktree);
    }

    service
        .tasks()
        .update_task(crate::commands::parse_id(&task_id)?, update_opts)
        .await?;
    log::info!("Successfully updated task: {}", task_id);
    Ok(())
}

/// Assign a workflow to a task
///
/// Associates the given workflow with the task for workflow state management.
#[tauri::command]
#[specta::specta]
pub async fn assign_workflow(
    state: State<'_, AppState>,
    scope: crate::events::ProjectScope,
    task_id: String,
    workflow_id: String,
) -> Result<(), CommandError> {
    let service = state.read_services(Some(&scope)).await?;
    log::info!(
        "assign_workflow called with task_id: '{}', workflow_id: '{}'",
        task_id,
        workflow_id
    );

    // Assign the workflow to the task
    service
        .tasks()
        .assign_workflow(
            crate::commands::parse_id(&task_id)?,
            crate::commands::parse_id(&workflow_id)?,
        )
        .await?;
    log::info!("Successfully assigned workflow to task: {}", task_id);
    Ok(())
}

/// Delete a task with optional cascade delete for child tasks
///
/// When cascade is true, deletes the task and all its descendants.
/// When cascade is false, deletes the task but orphans its children (they lose their parent).
///
/// This operation is atomic - either fully succeeds or fully fails.
#[tauri::command]
#[specta::specta]
pub async fn delete_task(
    state: State<'_, AppState>,
    scope: crate::events::ProjectScope,
    task_id: String,
    cascade: bool,
) -> Result<(), CommandError> {
    let service = state.read_services(Some(&scope)).await?;
    log::info!(
        "delete_task called with task_id: {}, cascade: {}",
        task_id,
        cascade
    );

    service
        .tasks()
        .delete_task(crate::commands::parse_id(&task_id)?, cascade)
        .await?;

    log::info!("Successfully deleted task: {}", task_id);
    Ok(())
}

// ============================================================================
// Section Mutation Commands
// ============================================================================

/// Add a section to a task
///
/// Creates a new section with the given type and content.
/// For step and testing_criterion types, content can be optional.
/// The order is assigned by Sacrum.
#[tauri::command]
#[specta::specta]
pub async fn add_section(
    state: State<'_, AppState>,
    scope: crate::events::ProjectScope,
    task_id: String,
    section_type: String,
    content: Option<String>,
) -> Result<Section, CommandError> {
    let service = state.read_services(Some(&scope)).await?;
    log::info!(
        "add_section called with task_id: {}, section_type: {}",
        task_id,
        section_type
    );

    // Parse section type
    let parsed_type = section_type
        .parse::<vertebrae_core::SectionType>()
        .map_err(|e| CommandError { message: e })?;
    let is_single_instance = parsed_type.is_single_instance();

    // Use provided content or empty string
    let section_content = content.unwrap_or_default();

    let section = vertebrae_core::Section {
        section_type: parsed_type,
        content: section_content,
        order: None,
        done: None,
        done_at: None,
        refs: Vec::new(),
    };

    let created = if is_single_instance {
        service
            .tasks()
            .upsert_section(crate::commands::parse_id(&task_id)?, section)
            .await?
    } else {
        service
            .tasks()
            .add_section(crate::commands::parse_id(&task_id)?, section)
            .await?
    };

    log::info!("Successfully added section to task: {}", task_id);
    Ok(created)
}

/// Edit a section's content by its ordinal (position)
///
/// Updates the content of an existing section identified by its type and ordinal.
#[tauri::command]
#[specta::specta]
#[expect(
    clippy::too_many_arguments,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub async fn edit_section(
    state: State<'_, AppState>,
    scope: crate::events::ProjectScope,
    task_id: String,
    section_type: String,
    ordinal: u32,
    new_content: String,
) -> Result<Section, CommandError> {
    let service = state.read_services(Some(&scope)).await?;
    log::info!(
        "edit_section called with task_id: {}, section_type: {}, ordinal: {}",
        task_id,
        section_type,
        ordinal
    );

    // Parse section type
    let parsed_type = section_type
        .parse::<vertebrae_core::SectionType>()
        .map_err(|e| CommandError { message: e })?;

    let updated = service
        .tasks()
        .edit_section_by_ordinal(
            crate::commands::parse_id(&task_id)?,
            parsed_type,
            ordinal,
            &new_content,
        )
        .await?;

    log::info!("Successfully edited section in task: {}", task_id);
    Ok(updated)
}

/// Toggle the completion status of a checklist item
///
/// Marks a checklist item as done or not done by toggling its done flag.
/// For checklist item sections only (other types will return an error).
#[tauri::command]
#[specta::specta]
pub async fn toggle_checklist_item_done(
    state: State<'_, AppState>,
    scope: crate::events::ProjectScope,
    task_id: String,
    ordinal: u32,
) -> Result<Section, CommandError> {
    let service = state.read_services(Some(&scope)).await?;
    log::info!(
        "toggle_checklist_item_done called with task_id: {}, ordinal: {}",
        task_id,
        ordinal
    );

    // Use service method to toggle the checklist item done status
    let updated = service
        .tasks()
        .toggle_checklist_item_done(crate::commands::parse_id(&task_id)?, ordinal)
        .await?;

    log::info!(
        "Successfully toggled checklist item done status for task: {}",
        task_id
    );
    Ok(updated)
}

/// Remove a section from a task by its ordinal (position)
///
/// Deletes a section identified by its type and ordinal.
/// Remaining sections of the same type are renumbered.
#[tauri::command]
#[specta::specta]
pub async fn remove_section(
    state: State<'_, AppState>,
    scope: crate::events::ProjectScope,
    task_id: String,
    section_type: String,
    ordinal: u32,
) -> Result<Section, CommandError> {
    let service = state.read_services(Some(&scope)).await?;
    log::info!(
        "remove_section called with task_id: {}, section_type: {}, ordinal: {}",
        task_id,
        section_type,
        ordinal
    );

    // Parse section type
    let parsed_type = section_type
        .parse::<vertebrae_core::SectionType>()
        .map_err(|e| CommandError { message: e })?;

    let removed = service
        .tasks()
        .remove_section_by_ordinal(crate::commands::parse_id(&task_id)?, parsed_type, ordinal)
        .await?;

    log::info!("Successfully removed section from task: {}", task_id);
    Ok(removed)
}

/// Add a code reference to a testing criterion section
///
/// Appends a code reference to an existing testing criterion section.
#[tauri::command]
#[specta::specta]
#[expect(
    clippy::too_many_arguments,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub async fn add_criterion_ref(
    state: State<'_, AppState>,
    scope: crate::events::ProjectScope,
    task_id: String,
    section_ordinal: u32,
    file_path: String,
    line_number: Option<u32>,
    name: Option<String>,
) -> Result<(), CommandError> {
    let service = state.read_services(Some(&scope)).await?;
    log::info!(
        "add_criterion_ref called with task_id: {}, section_ordinal: {}, file_path: {}",
        task_id,
        section_ordinal,
        file_path
    );

    // Get the task to find the section index (0-based) from ordinal
    let task = service
        .tasks()
        .get_task(crate::commands::parse_id(&task_id)?)
        .await?;

    // Find the section index (0-based) by ordinal within testing_criterion sections
    let section_index = task
        .sections
        .iter()
        .enumerate()
        .find(|(_, s)| {
            s.section_type == vertebrae_core::SectionType::TestingCriterion
                && s.order == Some(section_ordinal)
        })
        .map(|(idx, _)| idx)
        .ok_or_else(|| CommandError {
            message: format!(
                "Testing criterion section with ordinal {} not found in task {}",
                section_ordinal, task_id
            ),
        })?;

    // Create the code reference
    let code_ref = vertebrae_core::CodeRef {
        path: file_path,
        line_start: line_number,
        line_end: None,
        name,
        description: None,
    };

    service
        .tasks()
        .append_section_ref(
            crate::commands::parse_id(&task_id)?,
            section_index,
            &code_ref,
        )
        .await?;

    log::info!(
        "Successfully added code reference to testing criterion in task: {}",
        task_id
    );
    Ok(())
}

// ============================================================================
// Code Reference Commands
// ============================================================================

/// Add a code reference to a task
///
/// Appends a code reference with optional line numbers and description.
#[tauri::command]
#[specta::specta]
pub async fn add_code_ref(
    state: State<'_, AppState>,
    scope: crate::events::ProjectScope,
    task_id: String,
    reference: vertebrae_core::CodeRef,
) -> Result<(), CommandError> {
    let service = state.read_services(Some(&scope)).await?;
    service
        .tasks()
        .add_code_ref(crate::commands::parse_id(&task_id)?, reference)
        .await?;
    log::info!("Successfully added code_ref to task: {}", task_id);
    Ok(())
}

/// Remove code references from a task
///
/// Deletes one or more code references from the given task.
///
/// * `indices` - If provided, only these 0-based indices will be removed. Otherwise all are removed.
#[tauri::command]
#[specta::specta]
pub async fn remove_code_refs(
    state: State<'_, AppState>,
    scope: crate::events::ProjectScope,
    task_id: String,
    indices: Option<Vec<u32>>,
) -> Result<(), CommandError> {
    let service = state.read_services(Some(&scope)).await?;
    log::info!(
        "remove_code_refs called with task_id: {}, indices: {:?}",
        task_id,
        indices
    );

    // Convert u32 indices to usize for internal use
    let indices_usize = indices.map(|v| v.into_iter().map(|i| i as usize).collect::<Vec<usize>>());

    let removed_count = indices_usize.as_ref().map_or(0, Vec::len);
    service
        .tasks()
        .remove_code_refs(crate::commands::parse_id(&task_id)?, indices_usize)
        .await?;

    log::info!(
        "Successfully removed {} code_refs from task: {}",
        removed_count,
        task_id
    );
    Ok(())
}

/// Replace all code references for a task
///
/// Removes all existing code references and adds the provided ones.
#[tauri::command]
#[specta::specta]
pub async fn replace_code_refs(
    state: State<'_, AppState>,
    scope: crate::events::ProjectScope,
    task_id: String,
    refs: Vec<vertebrae_core::CodeRef>,
) -> Result<(), CommandError> {
    let service = state.read_services(Some(&scope)).await?;
    log::info!(
        "replace_code_refs called with task_id: {}, {} refs",
        task_id,
        refs.len()
    );

    service
        .tasks()
        .set_code_refs(crate::commands::parse_id(&task_id)?, &refs)
        .await?;

    log::info!("Successfully replaced code refs for task: {}", task_id);
    Ok(())
}

#[cfg(test)]
mod tests;
