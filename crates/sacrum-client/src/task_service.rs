use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use vertebrae_core::error::{ServiceError, ServiceResult};
use vertebrae_core::models::{
    BlockerNode, CodeRef, Level, Section, SectionType, StepType, Task, TaskFilter, TaskRun,
};
use vertebrae_core::service::{CreateTaskOptions, TaskShowBundle, UpdateTaskOptions};

use crate::client::{GraphqlClient, IdOnly, with_fragments};
use crate::hydration::{WorkflowIndex, WorkflowWithStepSummaries, hydrate_task};
use crate::queries::executions::TASK_RUN_FIELDS;
use crate::queries::tasks;
use crate::queries::workflows as wf_queries;
use uuid::Uuid;
use vertebrae_core::{ProjectId, StepId, TaskId, TaskKey, WorkflowId};

/// Display-only task title.
#[derive(Debug, Deserialize)]
struct TaskTitle {
    title: String,
}

#[derive(Debug, Deserialize)]
struct TaskPlacementRequirements {
    placement_requirements: Option<Vec<String>>,
    project: Option<ProjectPlacementPolicy>,
}

/// A task's project, and the workspace Sacrum assigned to it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AssignedTask {
    pub project_id: ProjectId,
    pub workspace: Option<TaskWorkspace>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TaskWorkspace {
    pub daemon_id: Option<Uuid>,
    pub worktree_path: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ProjectPlacementPolicy {
    require_capabilities: bool,
}

/// Where a task's work is checked out, and what names the task.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TaskCheckout {
    pub id: TaskId,
    pub key: Option<TaskKey>,
    pub level: Level,
    #[serde(default)]
    pub archived: bool,
    pub worktree: Option<String>,
}

/// Related roots for `vtb show`.
#[derive(Debug, Deserialize)]
struct ShowTaskRelated {
    #[serde(default)]
    parent: Option<Task>,
    #[serde(default)]
    workflow: Option<WorkflowWithStepSummaries>,
    #[serde(default)]
    task_runs: Vec<TaskRun>,
    #[serde(default)]
    workflows: Vec<WorkflowWithStepSummaries>,
}

/// Row IDs of a task's sections and code references. The core models do not
/// carry them, but section and reference mutations address rows by ID.
#[derive(Debug, Deserialize)]
struct TaskRowIds {
    #[serde(default)]
    sections: Vec<SectionRow>,
    #[serde(default)]
    code_refs: Vec<IdOnly>,
}

#[derive(Debug, Deserialize)]
struct SectionRow {
    id: String,
    section_type: String,
    #[serde(default)]
    section_order: Option<i32>,
    #[serde(default)]
    done: Option<bool>,
}

impl SectionRow {
    fn is(&self, section_type: &SectionType, ordinal: u32) -> bool {
        self.section_type == section_type.as_str()
            && self.section_order == i32::try_from(ordinal).ok()
    }
}

impl GraphqlClient {
    async fn fetch_lookups(&self) -> WorkflowIndex {
        WorkflowIndex::new(self.fetch_workflows().await.unwrap_or_default())
    }

    /// Resolve what Sacrum's task payload does not carry: workflow and step
    /// names and the current step type from the optional lookups, and
    /// dependency IDs from the nested blockers when they were loaded. Nested
    /// blockers, dependents and children are resolved the same way.
    pub fn hydrate_task(
        task: &mut Task,
        workflow_names: Option<&HashMap<WorkflowId, String>>,
        step_names: Option<&HashMap<StepId, String>>,
        step_types: Option<&HashMap<StepId, StepType>>,
    ) {
        hydrate_task(task, workflow_names, step_names, step_types);
    }

    /// Fetch a single task by ID with its relationships, unhydrated.
    async fn fetch_task(&self, id: TaskId) -> ServiceResult<Task> {
        let query = with_fragments(tasks::GET_TASK, &[tasks::TASK_FIELDS]);
        let variables = json!({ "id": id });
        Ok(self.execute(&query, variables, "task").await?)
    }

    /// Fetch a task together with the row IDs of its sections and code
    /// references, decoded from the same response.
    async fn fetch_task_with_row_ids(&self, id: TaskId) -> ServiceResult<(Task, TaskRowIds)> {
        let query = with_fragments(tasks::GET_TASK, &[tasks::TASK_FIELDS]);
        let variables = json!({ "id": id });
        let value: Value = self.execute(&query, variables, "task").await?;
        let decode_error =
            |e: serde_json::Error| ServiceError::validation_failed(format!("Invalid task: {e}"));
        let rows = TaskRowIds::deserialize(&value).map_err(decode_error)?;
        let task = Task::deserialize(value).map_err(decode_error)?;
        Ok((task, rows))
    }

    async fn fetch_task_summary(&self, id: TaskId) -> ServiceResult<Task> {
        let query = with_fragments(tasks::GET_TASK_SUMMARY, &[tasks::TASK_SUMMARY_FIELDS]);
        let variables = json!({ "id": id });
        Ok(self.execute(&query, variables, "task").await?)
    }

    /// Build GraphQL variables from a TaskFilter
    fn filter_to_variables(&self, filter: &TaskFilter) -> Value {
        let mut variables = json!({
            "project_id": self.project_id,
        });

        if let Some(level) = filter.levels.first() {
            variables["level"] = json!(level.as_str());
        }
        if let Some(priority) = filter.priorities.first() {
            variables["priority"] = json!(priority.as_str());
        }
        if let Some(ref parent_id) = filter.children_of {
            variables["parent_id"] = json!(parent_id);
        }
        if let Some(ref step_name) = filter.step_names.first() {
            variables["status"] = json!(step_name);
        }
        if !filter.tags.is_empty() {
            variables["tags"] = json!(filter.tags);
        }
        if let Some(ref search) = filter.search {
            variables["search"] = json!(search);
        }
        if let Some(ref workflow_id) = filter.workflow_id {
            variables["workflow_id"] = json!(workflow_id);
        }
        if let Some(ref step_id) = filter.step_id {
            variables["step_id"] = json!(step_id);
        }
        if filter.root_only {
            variables["root_only"] = json!(true);
        }
        if filter.include_archived {
            variables["includeArchived"] = json!(true);
        }

        variables
    }

    async fn fetch_task_list<T: serde::de::DeserializeOwned>(
        &self,
        filter: &TaskFilter,
    ) -> ServiceResult<Vec<T>> {
        let variables = self.filter_to_variables(filter);
        let query = with_fragments(tasks::LIST_TASKS, &[tasks::TASK_LIST_FIELDS]);
        Ok(self.execute(&query, variables, "tasks").await?)
    }

    pub async fn create_task(&self, options: CreateTaskOptions) -> ServiceResult<TaskId> {
        in_memory!(self, create_task(options));
        if options.title.trim().is_empty() {
            return Err(ServiceError::validation_failed("Title cannot be empty"));
        }

        let level_str = options.level.as_ref().map(|l| l.as_str().to_string());
        let priority_str = options.priority.as_ref().map(|p| p.as_str().to_string());

        let mut variables = json!({
            "project_id": self.project_id,
            "title": options.title,
        });

        if let Some(ref desc) = options.description {
            variables["description"] = json!(desc);
        }
        if let Some(ref level) = level_str {
            variables["level"] = json!(level);
        }
        if let Some(ref priority) = priority_str {
            variables["priority"] = json!(priority);
        }
        if !options.tags.is_empty() {
            variables["tags"] = json!(options.tags);
        }
        if let Some(ref parent_id) = options.parent_id {
            variables["parent_id"] = json!(parent_id);
        }
        if let Some(ref workflow_id) = options.workflow_id {
            variables["workflow_id"] = json!(workflow_id);
        }
        if let Some(ref worktree) = options.worktree {
            variables["worktree"] = json!(worktree);
        }

        let result: IdOnly<TaskId> = self
            .execute(tasks::CREATE_TASK, variables, "create_task")
            .await?;

        let task_id = result.id;

        // If there are dependencies, set them atomically after creation.
        if !options.depends_on.is_empty() {
            self.sync_dependencies(task_id, &options.depends_on).await?;
        }

        Ok(task_id)
    }

    pub async fn get_task(&self, id: TaskId) -> ServiceResult<Task> {
        in_memory!(self, get_task(id));
        let task = self.fetch_task(id).await?;
        Ok(self.fetch_lookups().await.hydrate(task))
    }

    pub async fn get_task_without_lookups(&self, id: TaskId) -> ServiceResult<Task> {
        in_memory!(self, get_task_without_lookups(id));
        let mut task = self.fetch_task(id).await?;
        hydrate_task(&mut task, None, None, None);
        Ok(task)
    }

    pub async fn get_task_summary(&self, id: TaskId) -> ServiceResult<Task> {
        in_memory!(self, get_task_summary(id));
        let task = self.fetch_task_summary(id).await?;
        Ok(self.fetch_lookups().await.hydrate(task))
    }

    /// The placement requirements a location must meet to run this task. Empty
    /// unless the project requires capabilities.
    pub async fn enforced_placement_requirements(&self, id: TaskId) -> ServiceResult<Vec<String>> {
        let task: TaskPlacementRequirements = self
            .execute(
                tasks::GET_TASK_PLACEMENT_REQUIREMENTS,
                json!({ "id": id }),
                "task",
            )
            .await?;
        let enforced = task
            .project
            .is_some_and(|project| project.require_capabilities);

        Ok(task
            .placement_requirements
            .filter(|_| enforced)
            .unwrap_or_default())
    }

    pub async fn assigned_task(&self, id: TaskId) -> ServiceResult<AssignedTask> {
        Ok(self
            .execute(tasks::GET_TASK_WORKSPACE, json!({ "id": id }), "task")
            .await?)
    }

    pub async fn get_task_title(&self, id: TaskId) -> ServiceResult<String> {
        in_memory!(self, get_task_title(id));
        let variables = json!({ "id": id });
        let response: TaskTitle = self
            .execute(tasks::GET_TASK_TITLE, variables, "task")
            .await?;
        Ok(response.title)
    }

    pub async fn get_task_titles(&self, ids: &[TaskId]) -> ServiceResult<Vec<(TaskId, String)>> {
        in_memory!(self, get_task_titles(ids));
        if ids.is_empty() {
            return Ok(Vec::new());
        }

        let mut variable_defs = Vec::with_capacity(ids.len());
        let mut roots = Vec::with_capacity(ids.len());
        let mut variables = serde_json::Map::new();

        for (index, id) in ids.iter().enumerate() {
            let variable = format!("id{index}");
            let alias = format!("task{index}");
            variable_defs.push(format!("${variable}: Uuid4!"));
            roots.push(format!("{alias}: task(id: ${variable}) {{ id title }}"));
            variables.insert(variable, json!(id));
        }

        let query = format!(
            "query TaskTitles({}) {{ {} }}",
            variable_defs.join(", "),
            roots.join(" ")
        );

        let response: HashMap<String, Option<TaskTitle>> = self
            .execute_compound(&query, Value::Object(variables))
            .await?;

        ids.iter()
            .enumerate()
            .map(|(index, requested_id)| {
                let alias = format!("task{index}");
                let title = response
                    .get(&alias)
                    .and_then(|task| task.as_ref())
                    .ok_or_else(|| ServiceError::task_not_found(requested_id))?;
                Ok((*requested_id, title.title.clone()))
            })
            .collect()
    }

    pub async fn get_task_show_bundle(&self, id: TaskId) -> ServiceResult<Option<TaskShowBundle>> {
        in_memory!(self, get_task_show_bundle(id));
        let task = self.fetch_task(id).await?;
        let include_parent = task.parent_id.is_some();
        let include_workflow = task.workflow_id.is_some();
        let parent_id = task.parent_id.unwrap_or(id);
        let workflow_id = task.workflow_id.unwrap_or_else(WorkflowId::nil);

        let query = with_fragments(
            tasks::SHOW_TASK_RELATED,
            &[
                tasks::TASK_SUMMARY_FIELDS,
                wf_queries::WORKFLOW_FIELDS,
                TASK_RUN_FIELDS,
            ],
        );
        let variables = json!({
            "project_id": self.project_id,
            "task_id": id,
            "parent_id": parent_id,
            "include_parent": include_parent,
            "workflow_id": workflow_id,
            "include_workflow": include_workflow,
        });

        let related: ShowTaskRelated = self.execute_compound(&query, variables).await?;
        let index = WorkflowIndex::new(related.workflows);
        let task = index.hydrate(task);
        let parent = related.parent.map(|parent| index.hydrate(parent));
        let workflow = related
            .workflow
            .map(|workflow| workflow.task_progress(task.current_step_id))
            .transpose()?;

        Ok(Some(TaskShowBundle {
            task,
            parent,
            workflow,
            run_history: related.task_runs,
        }))
    }

    pub async fn resolve_task_id(&self, prefix: &str) -> ServiceResult<TaskId> {
        in_memory!(self, resolve_task_id(prefix));
        let variables = json!({
            "project_id": self.project_id,
            "prefix": prefix,
        });

        let response: IdOnly<TaskId> = self
            .execute(tasks::RESOLVE_SHORT_ID, variables, "resolveShortId")
            .await
            .map_err(|_| ServiceError::task_not_found(prefix))?;

        Ok(response.id)
    }

    /// Resolve a human-readable task key (e.g. `VTB-12`) within this client's project.
    pub async fn resolve_key(&self, key: &str) -> ServiceResult<TaskId> {
        in_memory!(self, resolve_key(key));
        let variables = json!({
            "projectId": self.project_id,
            "key": key,
        });

        let response: Option<IdOnly<TaskId>> = self
            .execute(tasks::TASK_BY_KEY, variables, "taskByKey")
            .await
            .map_err(|error| {
                let service_error = ServiceError::from(error);
                if matches!(service_error, ServiceError::TaskNotFound { .. }) {
                    ServiceError::task_not_found(key)
                } else if let ServiceError::InvalidTaskKey { message, .. } = service_error {
                    ServiceError::invalid_task_key(key, message)
                } else {
                    service_error
                }
            })?;

        response
            .map(|entry| entry.id)
            .ok_or_else(|| ServiceError::task_not_found(key))
    }

    pub async fn update_task(&self, id: TaskId, options: UpdateTaskOptions) -> ServiceResult<()> {
        in_memory!(self, update_task(id, options));
        let mut variables = json!({ "id": id });

        if let Some(ref title) = options.title {
            variables["title"] = json!(title);
        }

        if let Some(value) = options.description {
            variables["description"] = json!(value);
        }

        if let Some(ref priority_opt) = options.priority {
            match priority_opt {
                Some(p) => variables["priority"] = json!(p.as_str()),
                None => variables["priority"] = Value::Null,
            }
        }

        if let Some(ref level) = options.level {
            variables["level"] = json!(level);
        }

        if let Some(archived) = options.archived {
            variables["archived"] = json!(archived);
        }

        if let Some(value) = options.parent_id {
            variables["parent_id"] = json!(value);
        }

        if let Some(value) = options.worktree {
            variables["worktree"] = json!(value);
        }

        // Handle tags: fetch current task, compute new tag set
        if !options.add_tags.is_empty() || !options.remove_tags.is_empty() {
            let mut tags = self.fetch_task(id).await?.tags;
            for tag in &options.add_tags {
                if !tags.contains(tag) {
                    tags.push(tag.clone());
                }
            }
            tags.retain(|t| !options.remove_tags.contains(t));
            variables["tags"] = json!(tags);
        }

        self.execute_void(tasks::UPDATE_TASK, variables).await?;
        Ok(())
    }

    pub async fn set_current_step(&self, task_id: TaskId, step_id: StepId) -> ServiceResult<()> {
        in_memory!(self, set_current_step(task_id, step_id));
        let variables = json!({
            "task_id": task_id,
            "step_id": step_id,
        });
        self.execute_void(tasks::MOVE_TO_STEP, variables).await?;
        Ok(())
    }

    pub async fn advance_to_step(&self, task_id: TaskId, step_id: StepId) -> ServiceResult<()> {
        in_memory!(self, advance_to_step(task_id, step_id));
        let variables = json!({
            "task_id": task_id,
            "step_id": step_id,
        });
        self.execute_void(tasks::ADVANCE_TO_STEP, variables).await?;
        Ok(())
    }

    pub async fn delete_task(&self, id: TaskId, cascade: bool) -> ServiceResult<()> {
        in_memory!(self, delete_task(id, cascade));
        let variables = json!({
            "id": id,
            "cascade": cascade,
        });
        self.execute_void(tasks::DELETE_TASK, variables).await?;
        Ok(())
    }

    pub async fn task_exists(&self, id: TaskId) -> ServiceResult<bool> {
        in_memory!(self, task_exists(id));
        match self.fetch_task(id).await {
            Ok(_) => Ok(true),
            Err(ServiceError::TaskNotFound { task_id: _ }) => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub async fn list_tasks(&self, filter: &TaskFilter) -> ServiceResult<Vec<Task>> {
        in_memory!(self, list_tasks(filter));
        let tasks = self.fetch_task_list(filter).await?;
        Ok(self.fetch_lookups().await.hydrate_all(tasks))
    }

    /// Every task of the project, archived ones too, with only what
    /// [`TaskCheckout`] holds.
    pub async fn list_task_checkouts(&self) -> ServiceResult<Vec<TaskCheckout>> {
        in_memory!(self, list_task_checkouts());
        let variables = json!({ "project_id": self.project_id, "includeArchived": true });
        Ok(self
            .execute(tasks::TASK_CHECKOUTS, variables, "tasks")
            .await?)
    }

    pub async fn list_tasks_for_display(
        &self,
        filter: &TaskFilter,
        mut report_invalid: impl FnMut(&str, serde_json::Error),
    ) -> ServiceResult<Vec<Task>> {
        in_memory!(self, list_tasks(filter));
        let rows = self.fetch_task_list::<Value>(filter).await?;
        let mut tasks = Vec::with_capacity(rows.len());

        for row in rows {
            match Task::deserialize(&row) {
                Ok(task) => tasks.push(task),
                Err(error) => {
                    let id = row.get("id").and_then(Value::as_str).unwrap_or("<unknown>");
                    report_invalid(id, error);
                }
            }
        }

        Ok(self.fetch_lookups().await.hydrate_all(tasks))
    }

    pub async fn list_tasks_without_lookups(
        &self,
        filter: &TaskFilter,
    ) -> ServiceResult<Vec<Task>> {
        in_memory!(self, list_tasks_without_lookups(filter));
        self.list_tasks_with_lookups(filter, None, None, None).await
    }

    pub async fn list_tasks_with_lookups(
        &self,
        filter: &TaskFilter,
        workflow_names: Option<&HashMap<WorkflowId, String>>,
        step_names: Option<&HashMap<StepId, String>>,
        step_types: Option<&HashMap<StepId, StepType>>,
    ) -> ServiceResult<Vec<Task>> {
        in_memory!(
            self,
            list_tasks_with_lookups(filter, workflow_names, step_names, step_types)
        );
        let mut tasks = self.fetch_task_list(filter).await?;
        for task in &mut tasks {
            hydrate_task(task, workflow_names, step_names, step_types);
        }
        Ok(tasks)
    }

    pub async fn list_ready(&self) -> ServiceResult<Vec<Task>> {
        in_memory!(self, list_ready());
        let query = with_fragments(tasks::READY_TASKS, &[tasks::READY_TASK_FIELDS]);
        let variables = json!({
            "project_id": self.project_id,
        });

        let tasks: Vec<Task> = self.execute(&query, variables, "list_ready").await?;
        Ok(self.fetch_lookups().await.hydrate_all(tasks))
    }

    pub async fn set_parent(&self, child_id: TaskId, parent_id: TaskId) -> ServiceResult<()> {
        in_memory!(self, set_parent(child_id, parent_id));
        let variables = json!({
            "id": child_id,
            "parent_id": parent_id,
        });
        self.execute_void(tasks::UPDATE_TASK, variables).await?;
        Ok(())
    }

    pub async fn remove_parent(&self, child_id: TaskId) -> ServiceResult<()> {
        in_memory!(self, remove_parent(child_id));
        let variables = json!({
            "id": child_id,
            "parent_id": Value::Null,
        });
        self.execute_void(tasks::UPDATE_TASK, variables).await?;
        Ok(())
    }

    pub async fn add_dependency(
        &self,
        task_id: TaskId,
        depends_on_id: TaskId,
    ) -> ServiceResult<()> {
        in_memory!(self, add_dependency(task_id, depends_on_id));
        let variables = json!({
            "task_id": task_id,
            "depends_on_id": depends_on_id,
        });
        self.execute_void(tasks::CREATE_DEPENDENCY, variables)
            .await?;
        Ok(())
    }

    pub async fn remove_dependency(
        &self,
        task_id: TaskId,
        depends_on_id: TaskId,
    ) -> ServiceResult<()> {
        in_memory!(self, remove_dependency(task_id, depends_on_id));
        let variables = json!({
            "task_id": task_id,
            "depends_on_id": depends_on_id,
        });
        self.execute_void(tasks::DELETE_DEPENDENCY, variables)
            .await?;
        Ok(())
    }

    pub async fn sync_dependencies(
        &self,
        task_id: TaskId,
        depends_on_ids: &[TaskId],
    ) -> ServiceResult<()> {
        in_memory!(self, sync_dependencies(task_id, depends_on_ids));
        let variables = json!({
            "task_id": task_id,
            "depends_on_ids": depends_on_ids,
        });
        self.execute_void(tasks::SYNC_TASK_DEPENDENCIES, variables)
            .await?;
        Ok(())
    }

    pub async fn get_blockers(&self, id: TaskId) -> ServiceResult<Vec<BlockerNode>> {
        in_memory!(self, get_blockers(id));
        // Use GET_TASK which returns nested blockers, then convert to BlockerNode
        let task = self.fetch_task(id).await?;
        let blockers = task
            .blockers
            .iter()
            .map(|b| BlockerNode {
                id: b.id,
                title: b.title.clone(),
                level: "task".to_string(),
                step_name: None,
                children: vec![],
            })
            .collect();
        Ok(blockers)
    }

    pub async fn get_incomplete_blockers_with_details(
        &self,
        id: TaskId,
    ) -> ServiceResult<Vec<Task>> {
        in_memory!(self, get_incomplete_blockers_with_details(id));
        let task = self.get_task(id).await?;
        Ok(task
            .blockers
            .into_iter()
            .filter(|blocker| blocker.completed_at.is_none())
            .collect())
    }

    pub async fn find_path(
        &self,
        from_id: TaskId,
        to_id: TaskId,
    ) -> ServiceResult<Option<Vec<TaskId>>> {
        in_memory!(self, find_path(from_id, to_id));
        let variables = json!({
            "from_id": from_id,
            "to_id": to_id,
        });
        let path: Vec<TaskId> = self
            .execute(tasks::FIND_PATH, variables, "find_path")
            .await?;
        if path.is_empty() {
            Ok(None)
        } else {
            Ok(Some(path))
        }
    }

    pub async fn get_parent(&self, task_id: TaskId) -> ServiceResult<Option<TaskId>> {
        in_memory!(self, get_parent(task_id));
        Ok(self.fetch_task(task_id).await?.parent_id)
    }

    pub async fn get_children(&self, task_id: TaskId) -> ServiceResult<Vec<TaskId>> {
        in_memory!(self, get_children(task_id));
        // Use GET_TASK which returns nested children
        let task = self.fetch_task(task_id).await?;
        Ok(task.children.into_iter().map(|c| c.id).collect())
    }

    pub async fn get_dependencies(&self, task_id: TaskId) -> ServiceResult<Vec<TaskId>> {
        in_memory!(self, get_dependencies(task_id));
        let task = self.fetch_task(task_id).await?;
        Ok(task.blockers.into_iter().map(|b| b.id).collect())
    }

    pub async fn get_dependents(&self, task_id: TaskId) -> ServiceResult<Vec<TaskId>> {
        in_memory!(self, get_dependents(task_id));
        let task = self.fetch_task(task_id).await?;
        Ok(task.dependents.into_iter().map(|d| d.id).collect())
    }

    pub async fn add_section(&self, id: TaskId, section: Section) -> ServiceResult<Section> {
        in_memory!(self, add_section(id, section));
        let mut variables = serde_json::Map::new();
        variables.insert("task_id".to_string(), json!(id));
        variables.insert(
            "section_type".to_string(),
            json!(section.section_type.as_str()),
        );
        variables.insert("content".to_string(), json!(section.content));
        variables.insert("done".to_string(), json!(section.done));
        if let Some(order) = section.order {
            variables.insert("section_order".to_string(), json!(order));
        }

        Ok(self
            .execute(
                tasks::CREATE_SECTION,
                Value::Object(variables),
                "create_section",
            )
            .await?)
    }

    pub async fn upsert_section(&self, id: TaskId, section: Section) -> ServiceResult<Section> {
        in_memory!(self, upsert_section(id, section));
        let mut variables = serde_json::Map::new();
        variables.insert("task_id".to_string(), json!(id));
        variables.insert(
            "section_type".to_string(),
            json!(section.section_type.as_str()),
        );
        variables.insert("content".to_string(), json!(section.content));
        variables.insert("done".to_string(), json!(section.done));
        if let Some(order) = section.order {
            variables.insert("section_order".to_string(), json!(order));
        }

        Ok(self
            .execute(
                tasks::UPSERT_SECTION,
                Value::Object(variables),
                "upsert_section",
            )
            .await?)
    }

    pub async fn remove_sections(
        &self,
        id: TaskId,
        section_type: SectionType,
        indices: Option<Vec<usize>>,
    ) -> ServiceResult<()> {
        in_memory!(self, remove_sections(id, section_type, indices));
        let (_, rows) = self.fetch_task_with_row_ids(id).await?;
        let matching_sections: Vec<&SectionRow> = rows
            .sections
            .iter()
            .filter(|s| s.section_type == section_type.as_str())
            .collect();

        match indices {
            Some(indices) => {
                for idx in indices {
                    if let Some(section) = matching_sections.get(idx) {
                        let vars = json!({ "id": section.id });
                        self.execute_void(tasks::DELETE_SECTION, vars).await?;
                    }
                }
            }
            None => {
                // Remove all sections of this type
                for section in matching_sections {
                    let vars = json!({ "id": section.id });
                    self.execute_void(tasks::DELETE_SECTION, vars).await?;
                }
            }
        }
        Ok(())
    }

    pub async fn edit_section_by_ordinal(
        &self,
        task_id: TaskId,
        section_type: SectionType,
        ordinal: u32,
        new_content: &str,
    ) -> ServiceResult<Section> {
        in_memory!(
            self,
            edit_section_by_ordinal(task_id, section_type, ordinal, new_content)
        );
        let (_, rows) = self.fetch_task_with_row_ids(task_id).await?;

        let section = rows
            .sections
            .iter()
            .find(|s| s.is(&section_type, ordinal))
            .ok_or_else(|| {
                ServiceError::validation_failed(format!(
                    "Section {} with order {} not found",
                    section_type.as_str(),
                    ordinal
                ))
            })?;

        let variables = json!({
            "id": section.id,
            "content": new_content,
        });
        Ok(self
            .execute(tasks::UPDATE_SECTION, variables, "update_section")
            .await?)
    }

    pub async fn remove_section_by_ordinal(
        &self,
        task_id: TaskId,
        section_type: SectionType,
        ordinal: u32,
    ) -> ServiceResult<Section> {
        in_memory!(
            self,
            remove_section_by_ordinal(task_id, section_type, ordinal)
        );
        let (task, rows) = self.fetch_task_with_row_ids(task_id).await?;

        let (index, section) = rows
            .sections
            .iter()
            .enumerate()
            .find(|(_, s)| s.is(&section_type, ordinal))
            .ok_or_else(|| {
                ServiceError::validation_failed(format!(
                    "Section {} with order {} not found",
                    section_type.as_str(),
                    ordinal
                ))
            })?;
        let removed = task.sections.get(index).cloned().ok_or_else(|| {
            ServiceError::validation_failed(format!(
                "Section {} with order {} not found",
                section_type.as_str(),
                ordinal
            ))
        })?;

        let variables = json!({ "id": section.id });
        self.execute_void(tasks::DELETE_SECTION, variables).await?;
        Ok(removed)
    }

    pub async fn mark_checklist_item_done(
        &self,
        id: TaskId,
        section_order: u32,
    ) -> ServiceResult<Section> {
        in_memory!(self, mark_checklist_item_done(id, section_order));
        let (_, rows) = self.fetch_task_with_row_ids(id).await?;

        let section = rows
            .sections
            .iter()
            .find(|s| s.is(&SectionType::ChecklistItem, section_order))
            .ok_or_else(|| {
                ServiceError::validation_failed(format!(
                    "Checklist item section with section_order {} not found",
                    section_order
                ))
            })?;

        let now = chrono::Utc::now().to_rfc3339();
        let variables = json!({
            "id": section.id,
            "done": true,
            "done_at": now,
        });
        Ok(self
            .execute(tasks::UPDATE_SECTION, variables, "update_section")
            .await?)
    }

    pub async fn toggle_section_done(
        &self,
        id: TaskId,
        section_type: SectionType,
        section_order: u32,
    ) -> ServiceResult<Section> {
        in_memory!(self, toggle_section_done(id, section_type, section_order));
        let (_, rows) = self.fetch_task_with_row_ids(id).await?;

        let section = rows
            .sections
            .iter()
            .find(|s| s.is(&section_type, section_order))
            .ok_or_else(|| {
                ServiceError::validation_failed(format!(
                    "Section {} with order {} not found",
                    section_type.as_str(),
                    section_order
                ))
            })?;

        let new_done = !section.done.unwrap_or(false);
        let done_at = new_done.then(|| chrono::Utc::now().to_rfc3339());
        let variables = json!({
            "id": section.id,
            "done": new_done,
            "done_at": done_at,
        });

        Ok(self
            .execute(tasks::UPDATE_SECTION, variables, "update_section")
            .await?)
    }

    pub async fn swap_section_orders(
        &self,
        id: TaskId,
        section_type: SectionType,
        first: u32,
        second: u32,
    ) -> ServiceResult<()> {
        in_memory!(self, swap_section_orders(id, section_type, first, second));
        let (_, rows) = self.fetch_task_with_row_ids(id).await?;

        let find = |ordinal: u32| {
            rows.sections
                .iter()
                .find(|s| s.is(&section_type, ordinal))
                .ok_or_else(|| {
                    ServiceError::validation_failed(format!(
                        "Section {} with order {} not found",
                        section_type.as_str(),
                        ordinal
                    ))
                })
        };
        let first_row = find(first)?;
        let second_row = find(second)?;

        let parking_order = rows
            .sections
            .iter()
            .filter(|s| s.section_type == section_type.as_str())
            .filter_map(|s| s.section_order)
            .max()
            .unwrap_or(0)
            + 1;

        for (row, order) in [
            (first_row, Some(parking_order)),
            (second_row, first_row.section_order),
            (first_row, second_row.section_order),
        ] {
            let variables = json!({ "id": row.id, "section_order": order });
            self.execute_void(tasks::REORDER_SECTION, variables).await?;
        }
        Ok(())
    }

    pub async fn add_code_ref(&self, id: TaskId, code_ref: CodeRef) -> ServiceResult<()> {
        in_memory!(self, add_code_ref(id, code_ref));
        let variables = json!({
            "task_id": id,
            "path": code_ref.path,
            "line_start": code_ref.line_start,
            "line_end": code_ref.line_end,
            "name": code_ref.name,
            "description": code_ref.description,
        });
        self.execute_void(tasks::CREATE_CODE_REF, variables).await?;
        Ok(())
    }

    pub async fn remove_code_refs(
        &self,
        id: TaskId,
        indices: Option<Vec<usize>>,
    ) -> ServiceResult<()> {
        in_memory!(self, remove_code_refs(id, indices));
        match indices {
            Some(indices) => {
                let (_, rows) = self.fetch_task_with_row_ids(id).await?;
                for idx in indices {
                    if let Some(code_ref) = rows.code_refs.get(idx) {
                        let variables = json!({ "id": code_ref.id });
                        self.execute_void(tasks::DELETE_CODE_REF, variables).await?;
                    }
                }
            }
            None => {
                let variables = json!({ "task_id": id });
                self.execute_void(tasks::DELETE_TASK_CODE_REFS, variables)
                    .await?;
            }
        }
        Ok(())
    }

    pub async fn set_code_refs(&self, id: TaskId, code_refs: &[CodeRef]) -> ServiceResult<()> {
        in_memory!(self, set_code_refs(id, code_refs));
        let refs: Vec<Value> = code_refs
            .iter()
            .enumerate()
            .map(|(order, code_ref)| {
                json!({
                    "path": &code_ref.path,
                    "line_start": code_ref.line_start,
                    "line_end": code_ref.line_end,
                    "name": &code_ref.name,
                    "description": &code_ref.description,
                    "order": order,
                })
            })
            .collect();

        let variables = json!({
            "task_id": id,
            "refs": refs,
        });

        let _updated: Vec<CodeRef> = self
            .execute(tasks::SET_CODE_REFS, variables, "set_code_refs")
            .await?;
        Ok(())
    }

    pub async fn append_ref(&self, id: TaskId, code_ref: &CodeRef) -> ServiceResult<()> {
        in_memory!(self, append_ref(id, code_ref));
        self.add_code_ref(id, code_ref.clone()).await
    }

    pub async fn append_section_ref(
        &self,
        id: TaskId,
        section_index: usize,
        code_ref: &CodeRef,
    ) -> ServiceResult<()> {
        in_memory!(self, append_section_ref(id, section_index, code_ref));
        let (_, rows) = self.fetch_task_with_row_ids(id).await?;
        let section = rows.sections.get(section_index).ok_or_else(|| {
            ServiceError::validation_failed(format!("Section at index {} not found", section_index))
        })?;

        let variables = json!({
            "section_id": section.id,
            "path": code_ref.path,
            "line_start": code_ref.line_start,
            "line_end": code_ref.line_end,
            "name": code_ref.name,
            "description": code_ref.description,
        });
        self.execute_void(tasks::CREATE_CODE_REF, variables).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vertebrae_core::models::{Level, Priority};
    use vertebrae_core::{Id, fixture_id as fid};

    fn create_test_client() -> GraphqlClient {
        GraphqlClient::new(crate::config::SacrumConfig::new(
            "http://localhost:4000".to_string(),
            "token".to_string(),
            fid("test-project"),
        ))
    }

    /// A Sacrum `TaskFields` payload with every optional field null.
    fn make_task_response(id: &str, title: &str) -> serde_json::Value {
        let id = &fid(id);
        json!({
            "id": id,
            "project_id": fid("test-project"),
            "title": title,
            "description": null,
            "level": "task",
            "priority": null,
            "tags": [],
            "workflow_id": null,
            "current_step_id": null,
            "run_controls": null,
            "archived": false,
            "worktree": null,
            "rejection_reason": null,
            "parent_id": null,
            "dependency_ids": [],
            "sections": [],
            "code_refs": [],
            "blockers": [],
            "dependents": [],
            "children": [],
            "started_at": null,
            "completed_at": null,
            "inserted_at": null,
            "updated_at": null,
        })
    }

    fn decode_task(value: serde_json::Value) -> Task {
        let mut task = serde_json::from_value(value).expect("task decodes");
        hydrate_task(&mut task, None, None, None);
        task
    }

    fn step_summary(
        id: &str,
        name: &str,
        step_type: Option<&str>,
        order: i32,
    ) -> serde_json::Value {
        let id = &fid(id);
        json!({ "id": id, "name": name, "step_type": step_type, "step_order": order })
    }

    fn workflow_response_with_steps(steps: Vec<serde_json::Value>) -> WorkflowWithStepSummaries {
        serde_json::from_value(json!({
            "id": fid("wf-1"),
            "name": "Workflow",
            "description": null,
            "is_default": null,
            "display_order": null,
            "metadata": null,
            "initial_step_id": null,
            "kanban_column": null,
            "factory_name": null,
            "project_id": fid("test-project"),
            "workflow_steps": steps,
            "transitions": null,
            "inserted_at": null,
            "updated_at": null,
        }))
        .expect("workflow decodes")
    }

    #[test]
    fn workflow_info_sorts_steps_before_prev_next() {
        let workflow = workflow_response_with_steps(vec![
            step_summary("step-3", "Done", None, 2),
            step_summary("step-1", "Backlog", None, 0),
            step_summary("step-2", "In Progress", None, 1),
        ]);

        let step = Some(Id::fixture("step-2"));
        let info = workflow.clone().task_progress(step).unwrap();
        let navigation = workflow.navigation(info.id, step);
        assert_eq!(json!(info), json!(navigation));

        assert_eq!(info.current_step_index, 1);
        assert_eq!(info.current_step_name, "In Progress");
        assert_eq!(info.prev_step_name.as_deref(), Some("Backlog"));
        assert_eq!(info.next_step_name.as_deref(), Some("Done"));
    }

    #[test]
    fn task_progress_preserves_unresolved_steps_while_navigation_selects_only_known_steps() {
        let workflow = workflow_response_with_steps(vec![
            step_summary("second", "Review", None, 1),
            step_summary("first", "Start", None, 0),
        ]);

        for requested in [None, Some(Id::fixture("unknown"))] {
            let progress = workflow.clone().task_progress(requested).unwrap();
            let navigation = workflow.clone().navigation(progress.id, requested);

            assert_eq!(progress.current_step_id, requested);
            assert!(progress.current_step_name.is_empty());
            assert_eq!(progress.next_step_name.as_deref(), Some("Review"));

            let first = requested.is_none();
            assert_eq!(
                navigation.current_step_id,
                first.then(|| Id::fixture("first"))
            );
            assert_eq!(
                navigation.next_step_name.as_deref(),
                first.then_some("Review")
            );
        }
    }

    #[test]
    fn hydrate_task_resolves_step_type_from_workflow_lookups() {
        let workflow = workflow_response_with_steps(vec![step_summary(
            "step-route",
            "Review",
            Some("route"),
            0,
        )]);
        let mut unrelated = workflow_response_with_steps(vec![]);
        unrelated.workflow.id = Some(Id::fixture("unrelated"));
        let index = WorkflowIndex::new(vec![workflow.clone(), unrelated.clone()]);
        let reversed = WorkflowIndex::new(vec![unrelated, workflow]);

        let mut response = make_task_response("task-review", "Review task");
        response["workflow_id"] = json!(fid("wf-1"));
        response["current_step_id"] = json!(fid("step-route"));
        let mut blocker = make_task_response("blocker", "Blocker");
        blocker["workflow_id"] = json!(fid("wf-1"));
        blocker["current_step_id"] = json!(fid("step-route"));
        response["blockers"] = json!([blocker]);

        let original: Task = serde_json::from_value(response).unwrap();
        let task = index.hydrate(original.clone());
        assert_eq!(json!(index.hydrate(task.clone())), json!(task));
        assert_eq!(json!(reversed.hydrate(original)), json!(task));

        assert_eq!(task.workflow_name.as_deref(), Some("Workflow"));
        assert_eq!(task.step_name.as_deref(), Some("Review"));
        assert_eq!(task.step_type, Some(StepType::Route));
        assert_eq!(task.blockers[0].step_name.as_deref(), Some("Review"));
        assert_eq!(task.blockers[0].step_type, Some(StepType::Route));
    }

    #[test]
    fn test_decode_task() {
        let mut response = make_task_response("task-123", "Test Task");
        response["description"] = json!("Task description");
        response["level"] = json!("ticket");
        response["priority"] = json!("high");
        response["tags"] = json!(["rust"]);

        let task = decode_task(response);

        assert_eq!(task.id, Id::fixture("task-123"));
        assert_eq!(task.title, "Test Task");
        assert_eq!(task.project_id, Some(Id::fixture("test-project")));
        assert_eq!(task.description, Some("Task description".to_string()));
        assert_eq!(task.level, Level::Ticket);
        assert_eq!(task.priority, Some(Priority::High));
        assert_eq!(task.tags, vec!["rust"]);
    }

    #[test]
    fn test_decode_task_with_minimal_data() {
        let task = decode_task(make_task_response("task-456", "Minimal Task"));

        assert_eq!(task.id, Id::fixture("task-456"));
        assert_eq!(task.title, "Minimal Task");
        assert_eq!(task.description, None);
        assert_eq!(task.priority, None);
        assert_eq!(task.level, Level::Task);
        assert!(task.tags.is_empty());
    }

    #[test]
    fn test_decode_task_reads_nullable_number_and_key() {
        let task = decode_task(make_task_response("task-unkeyed", "Unkeyed"));
        assert_eq!((task.number, task.key), (None, None));

        let mut response = make_task_response("task-keyed", "Keyed");
        response["number"] = json!(7);
        response["key"] = json!("VTB-7");
        let task = decode_task(response);
        assert_eq!(task.number, Some(7));
        assert_eq!(
            task.key.map(|key| key.to_string()).as_deref(),
            Some("VTB-7")
        );
    }

    #[test]
    fn test_decode_task_rejects_unknown_level_and_priority() {
        let mut response = make_task_response("task-odd", "Odd");
        response["level"] = json!("saga");
        assert!(serde_json::from_value::<Task>(response).is_err());

        let mut response = make_task_response("task-odd", "Odd");
        response["priority"] = json!("urgent");
        assert!(serde_json::from_value::<Task>(response).is_err());

        let mut response = make_task_response("task-null", "Null level");
        response["level"] = json!(null);
        assert_eq!(decode_task(response).level, Level::Task);
    }

    #[test]
    fn test_decode_task_with_sections() {
        let mut response = make_task_response("task-sec", "With Sections");
        response["sections"] = json!([{
            "id": fid("sec-1"),
            "section_type": "checklist_item",
            "content": "Do this",
            "section_order": 1,
            "done": true,
            "done_at": null,
            "inserted_at": null,
            "updated_at": null,
            "code_refs": [],
        }]);

        let task = decode_task(response);
        assert_eq!(task.sections.len(), 1);
        assert_eq!(task.sections[0].section_type, SectionType::ChecklistItem);
        assert_eq!(task.sections[0].content, "Do this");
        assert_eq!(task.sections[0].order, Some(1));
        assert_eq!(task.sections[0].done, Some(true));
    }

    #[test]
    fn test_decode_task_with_code_refs() {
        let mut response = make_task_response("task-ref", "With Refs");
        response["code_refs"] = json!([{
            "id": fid("ref-1"),
            "task_id": fid("task-ref"),
            "section_id": null,
            "path": "src/main.rs",
            "line_start": 42,
            "line_end": 50,
            "name": "main_fn",
            "description": null,
            "inserted_at": null,
            "updated_at": null,
        }]);

        let task = decode_task(response);
        assert_eq!(task.code_refs.len(), 1);
        assert_eq!(task.code_refs[0].path, "src/main.rs");
        assert_eq!(task.code_refs[0].line_start, Some(42));
        assert_eq!(task.code_refs[0].line_end, Some(50));
    }

    #[test]
    fn test_task_row_ids_follow_section_and_ref_order() {
        let mut response = make_task_response("task-rows", "Rows");
        response["sections"] = json!([
            {"id": fid("sec-a"), "section_type": "goal", "content": "g", "section_order": 0},
            {"id": fid("sec-b"), "section_type": "checklist_item", "content": "c", "section_order": 2, "done": false},
        ]);
        response["code_refs"] = json!([{"id": fid("ref-a"), "path": "src/lib.rs"}]);

        let rows = TaskRowIds::deserialize(&response).unwrap();

        assert_eq!(rows.sections[1].id, fid("sec-b"));
        assert!(rows.sections[1].is(&SectionType::ChecklistItem, 2));
        assert!(!rows.sections[1].is(&SectionType::ChecklistItem, 1));
        assert_eq!(rows.sections[1].done, Some(false));
        assert_eq!(rows.code_refs[0].id, fid("ref-a"));
    }

    #[test]
    fn test_decode_task_run_controls_active_run() {
        let mut response = make_task_response("task-run", "Running");
        response["run_controls"] = json!({
            "runnable": false,
            "stoppable": true,
            "disabled_reason_code": "active_run",
            "disabled_reason": "Task already has an active run",
            "active_run": {
                "id": fid("run-1"),
                "task_id": fid("task-run"),
                "project_id": fid("test-project"),
                "status": "executing",
                "latest_step_execution_id": fid("exec-1"),
            },
        });

        let task = decode_task(response);
        let controls = task.run_controls.expect("run controls decode");
        assert!(controls.stoppable);
        let run = controls.active_run.expect("active run decodes");
        assert_eq!(run.id, Id::fixture("run-1"));
        assert_eq!(run.project_id, Id::fixture("test-project"));
        assert_eq!(run.status, vertebrae_core::models::TaskRunStatus::Executing);
        assert_eq!(run.latest_step_execution_id, Some(Id::fixture("exec-1")));
    }

    #[test]
    fn test_decode_task_with_timestamps() {
        let mut response = make_task_response("task-ts", "With Timestamps");
        response["inserted_at"] = json!("2024-01-01T00:00:00Z");
        response["updated_at"] = json!("2024-01-02T00:00:00Z");
        response["started_at"] = json!("2024-01-01T12:00:00Z");

        let task = decode_task(response);
        assert!(task.created_at.is_some());
        assert!(task.updated_at.is_some());
        assert!(task.started_at.is_some());
        assert!(task.completed_at.is_none());
    }

    #[test]
    fn test_decode_task_list_projection_defaults_detail_fields() {
        let task = decode_task(json!({
            "id": fid("task-list"),
            "project_id": fid("test-project"),
            "title": "List Task",
            "level": "task",
            "updated_at": "2026-08-23T12:34:56Z",
        }));

        assert_eq!(task.title, "List Task");
        assert_eq!(
            task.updated_at.unwrap().to_rfc3339(),
            "2026-08-23T12:34:56+00:00"
        );
        assert!(task.description.is_none());
        assert!(task.sections.is_empty());
        assert!(task.code_refs.is_empty());
        assert!(task.worktree.is_none());
        assert!(task.rejection_reason.is_none());
        assert!(task.dependency_ids.is_empty());
    }

    #[test]
    fn test_decode_section_all_types() {
        let types = vec![
            ("goal", SectionType::Goal),
            ("context", SectionType::Context),
            ("checklist_item", SectionType::ChecklistItem),
            ("testing_criterion", SectionType::TestingCriterion),
            ("constraint", SectionType::Constraint),
        ];

        for (type_str, expected_type) in types {
            let section: Section = serde_json::from_value(json!({
                "id": fid("s-1"),
                "section_type": type_str,
                "content": "content",
                "section_order": 0,
                "done": null,
                "done_at": null,
                "inserted_at": null,
                "updated_at": null,
                "code_refs": [],
            }))
            .unwrap();
            assert_eq!(section.section_type, expected_type);
        }
    }

    #[test]
    fn test_create_section_query_requests_returned_order_fields() {
        assert!(tasks::CREATE_SECTION.contains("create_section("));
        assert!(tasks::CREATE_SECTION.contains(
            "id\n            section_type\n            content\n            section_order"
        ));
    }

    #[test]
    fn test_decode_task_with_workflow_fields() {
        let mut response = make_task_response("task-wf", "Workflow Task");
        response["workflow_id"] = json!(fid("wf-123"));
        response["current_step_id"] = json!(fid("step-456"));
        response["rejection_reason"] = json!("reason");

        let task = decode_task(response);

        assert_eq!(task.workflow_id, Some(Id::fixture("wf-123")));
        assert_eq!(task.current_step_id, Some(Id::fixture("step-456")));
        assert_eq!(task.rejection_reason.as_deref(), Some("reason"));
    }

    #[test]
    fn test_hydrate_task_dependency_ids_from_blockers() {
        let mut response = make_task_response("task-deps", "With Blockers");
        response["dependency_ids"] = json!([fid("stale")]);
        response["blockers"] = json!([
            make_task_response("blocker-1", "Blocker 1"),
            make_task_response("blocker-2", "Blocker 2"),
        ]);

        let task = decode_task(response);
        assert_eq!(
            task.dependency_ids,
            vec![Id::fixture("blocker-1"), Id::fixture("blocker-2")]
        );
    }

    #[test]
    fn test_hydrate_task_keeps_dependency_ids_without_blockers() {
        let mut response = make_task_response("task-deps", "Listed");
        response["dependency_ids"] = json!([fid("dep-1")]);

        let task = decode_task(response);
        assert_eq!(task.dependency_ids, vec![Id::fixture("dep-1")]);
    }

    #[test]
    fn test_decode_task_children_populated() {
        let mut response = make_task_response("task-parent", "Parent Task");
        response["children"] = json!([
            make_task_response("child-1", "Child 1"),
            make_task_response("child-2", "Child 2"),
        ]);

        let task = decode_task(response);
        assert_eq!(task.id, Id::fixture("task-parent"));
        assert_eq!(task.children.len(), 2);
        assert_eq!(task.children[0].id, Id::fixture("child-1"));
        assert_eq!(task.children[1].id, Id::fixture("child-2"));
    }

    #[test]
    fn test_decode_task_with_worktree() {
        let mut response = make_task_response("task-wt", "Worktree Task");
        response["worktree"] = json!("/home/user/projects/my-worktree");

        let task = decode_task(response);
        assert_eq!(task.id, Id::fixture("task-wt"));
        assert_eq!(
            task.worktree.as_deref(),
            Some("/home/user/projects/my-worktree")
        );
    }

    #[test]
    fn test_decode_task_without_worktree() {
        let task = decode_task(make_task_response("task-no-wt", "No Worktree"));
        assert!(task.worktree.is_none());
    }

    // =========================================================================
    // Wiremock integration tests for task service GraphQL methods
    // =========================================================================

    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn create_wiremock_service(server_url: &str) -> GraphqlClient {
        let client = GraphqlClient::new(crate::config::SacrumConfig::new(
            server_url.to_string(),
            "test-token".to_string(),
            fid("test-project"),
        ));
        client
    }

    async fn captured_variables(server: &MockServer) -> serde_json::Value {
        let received = server
            .received_requests()
            .await
            .expect("received_requests must be enabled");
        assert_eq!(
            received.len(),
            1,
            "expected exactly one GraphQL request, got {}",
            received.len()
        );
        let body: serde_json::Value =
            serde_json::from_slice(&received[0].body).expect("body must be valid JSON");
        body.get("variables")
            .cloned()
            .expect("graphql request must include `variables`")
    }

    async fn captured_graphql_bodies(server: &MockServer) -> Vec<serde_json::Value> {
        server
            .received_requests()
            .await
            .expect("received_requests must be enabled")
            .into_iter()
            .map(|request| serde_json::from_slice(&request.body).expect("body must be valid JSON"))
            .collect()
    }

    fn gql_task_data(id: &str, title: &str) -> serde_json::Value {
        let id = &fid(id);
        json!({
            "id": id,
            "project_id": fid("test-project"),
            "title": title,
            "level": "task",
            "tags": [],
            "dependency_ids": [],
            "sections": [],
            "code_refs": [],
            "blockers": [],
            "dependents": [],
            "children": []
        })
    }

    /// Mount empty workflow lookup mocks for GraphQL
    async fn mount_empty_lookups(server: &MockServer) {
        // Mock for LIST_WORKFLOWS
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("ListWorkflows"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "workflows": [] }
            })))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn test_create_task_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("CreateTask"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "create_task": { "id": fid("task-new") } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let id = service
            .create_task(CreateTaskOptions::new("New Task"))
            .await
            .unwrap();

        assert_eq!(id, Id::fixture("task-new"));
        let variables = captured_variables(&server).await;
        assert!(!variables.as_object().unwrap().contains_key("worktree"));
    }

    #[tokio::test]
    async fn test_create_task_forwards_worktree_variable() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("CreateTask"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "create_task": { "id": fid("task-worktree") } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        service
            .create_task(CreateTaskOptions::new("Task").with_worktree("/tmp/worktree"))
            .await
            .unwrap();

        let variables = captured_variables(&server).await;
        assert_eq!(variables["worktree"], "/tmp/worktree");
    }

    #[tokio::test]
    async fn test_create_task_empty_title_rejected() {
        let server = MockServer::start().await;
        let service = create_wiremock_service(&server.uri());

        let result = service.create_task(CreateTaskOptions::new("  ")).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_get_task_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("GetTask"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "task": gql_task_data("task-1", "My Task") }
            })))
            .mount(&server)
            .await;
        mount_empty_lookups(&server).await;

        let service = create_wiremock_service(&server.uri());
        let task = service.get_task(Id::fixture("task-1")).await.unwrap();

        assert_eq!(task.id, Id::fixture("task-1"));
        assert_eq!(task.title, "My Task");
    }

    #[tokio::test]
    async fn test_get_incomplete_blockers_uses_embedded_completed_at_without_n_plus_one() {
        let server = MockServer::start().await;

        let mut task_data = gql_task_data("task-1", "Blocked task");
        let mut open_done_step = gql_task_data("blocker-open-done", "Open blocker at done step");
        open_done_step["workflow_id"] = json!(fid("wf-1"));
        open_done_step["current_step_id"] = json!(fid("step-done"));
        let mut completed_review = gql_task_data("blocker-completed-review", "Completed blocker");
        completed_review["workflow_id"] = json!(fid("wf-1"));
        completed_review["current_step_id"] = json!(fid("step-review"));
        completed_review["completed_at"] = json!("2026-01-01T00:00:00Z");
        task_data["dependency_ids"] =
            json!([fid("blocker-open-done"), fid("blocker-completed-review")]);
        task_data["blockers"] = json!([open_done_step, completed_review]);

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("GetTask"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "task": task_data }
            })))
            .mount(&server)
            .await;
        mount_empty_lookups(&server).await;

        let service = create_wiremock_service(&server.uri());
        let blockers = service
            .get_incomplete_blockers_with_details(Id::fixture("task-1"))
            .await
            .unwrap();

        assert_eq!(blockers.len(), 1);
        assert_eq!(blockers[0].id, Id::fixture("blocker-open-done"));
        assert!(blockers[0].completed_at.is_none());

        let bodies = captured_graphql_bodies(&server).await;
        assert_eq!(
            bodies.len(),
            2,
            "should fetch target task and workflow lookups only"
        );
        assert_eq!(
            bodies
                .iter()
                .filter(|body| body["query"].as_str().unwrap().contains("GetTask"))
                .count(),
            1
        );
        assert_eq!(
            bodies
                .iter()
                .filter(|body| body["query"].as_str().unwrap().contains("ListWorkflows"))
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn test_get_task_titles_batches_aliases_in_order() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("query TaskTitles"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "task0": { "id": fid("task-a"), "title": "Alpha", "level": "task" },
                    "task1": { "id": fid("task-b"), "title": "Beta", "level": "task" }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let titles = service
            .get_task_titles(&[Id::fixture("task-a"), Id::fixture("task-b")])
            .await
            .unwrap();

        assert_eq!(
            titles,
            vec![
                (Id::fixture("task-a"), "Alpha".to_string()),
                (Id::fixture("task-b"), "Beta".to_string())
            ]
        );

        let bodies = captured_graphql_bodies(&server).await;
        let query = bodies[0]["query"].as_str().unwrap();
        assert!(query.contains("$id0: Uuid4!"));
        assert!(query.contains("task0: task(id: $id0)"));
        assert!(query.contains("$id1: Uuid4!"));
        assert!(query.contains("task1: task(id: $id1)"));
        assert_eq!(bodies[0]["variables"]["id0"], fid("task-a"));
        assert_eq!(bodies[0]["variables"]["id1"], fid("task-b"));
    }

    #[tokio::test]
    async fn placement_requirements_apply_only_when_the_project_enforces_them() {
        for (task, expected) in [
            (
                json!({"placement_requirements": ["tool:xcode"], "project": {"require_capabilities": true}}),
                vec!["tool:xcode".to_string()],
            ),
            (
                json!({"placement_requirements": ["tool:xcode"], "project": {"require_capabilities": false}}),
                vec![],
            ),
            (
                json!({"placement_requirements": null, "project": {"require_capabilities": true}}),
                vec![],
            ),
        ] {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/graphql"))
                .and(body_string_contains("GetTaskPlacementRequirements"))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(json!({"data": {"task": task}})),
                )
                .mount(&server)
                .await;

            let requirements = create_wiremock_service(&server.uri())
                .enforced_placement_requirements(Id::fixture("task-a"))
                .await
                .unwrap();

            assert_eq!(requirements, expected);
            let bodies = captured_graphql_bodies(&server).await;
            assert_eq!(bodies[0]["variables"]["id"], fid("task-a"));
        }
    }

    #[tokio::test]
    async fn test_get_task_titles_empty_sends_no_request() {
        let server = MockServer::start().await;

        let service = create_wiremock_service(&server.uri());
        let titles = service.get_task_titles(&[]).await.unwrap();

        assert!(titles.is_empty());
        assert!(captured_graphql_bodies(&server).await.is_empty());
    }

    #[tokio::test]
    async fn test_get_task_titles_missing_alias_returns_not_found() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("query TaskTitles"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "task0": { "id": fid("task-a"), "title": "Alpha", "level": "task" }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service
            .get_task_titles(&[Id::fixture("task-a"), Id::fixture("task-b")])
            .await;

        assert!(matches!(result, Err(ServiceError::TaskNotFound { .. })));
    }

    #[tokio::test]
    async fn test_get_task_show_bundle_sets_include_flags_and_maps_response() {
        let server = MockServer::start().await;

        let mut task_data = gql_task_data("task-1", "Child");
        task_data["parent_id"] = json!(fid("parent-1"));
        task_data["workflow_id"] = json!(fid("wf-1"));
        task_data["current_step_id"] = json!(fid("step-2"));

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("GetTask"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "task": task_data }
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("ShowTaskRelated"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "parent": gql_task_data("parent-1", "Parent"),
                    "workflow": {
                        "id": fid("wf-1"),
                        "name": "Workflow",
                        "workflow_steps": [
                            { "id": fid("step-2"), "name": "Current", "step_order": 1 },
                            { "id": fid("step-1"), "name": "Previous", "step_order": 0 }
                        ]
                    },
                    "task_runs": [],
                    "workflows": [
                        {
                            "id": fid("wf-1"),
                            "name": "Workflow",
                            "workflow_steps": [
                                { "id": fid("step-1"), "name": "Previous", "step_order": 0 },
                                { "id": fid("step-2"), "name": "Current", "step_order": 1 }
                            ]
                        }
                    ]
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let bundle = service
            .get_task_show_bundle(Id::fixture("task-1"))
            .await
            .unwrap()
            .unwrap();

        assert_eq!(bundle.task.title, "Child");
        assert_eq!(
            bundle.parent.as_ref().map(|task| task.title.as_str()),
            Some("Parent")
        );
        let workflow = bundle.workflow.unwrap();
        assert_eq!(workflow.current_step_name, "Current");
        assert_eq!(workflow.prev_step_name.as_deref(), Some("Previous"));

        let bodies = captured_graphql_bodies(&server).await;
        let related_body = bodies
            .iter()
            .find(|body| body["query"].as_str().unwrap().contains("ShowTaskRelated"))
            .expect("ShowTaskRelated request should be sent");
        assert_eq!(related_body["variables"]["parent_id"], fid("parent-1"));
        assert_eq!(related_body["variables"]["workflow_id"], fid("wf-1"));
        assert_eq!(related_body["variables"]["include_parent"], true);
        assert_eq!(related_body["variables"]["include_workflow"], true);
    }

    #[tokio::test]
    async fn test_update_task_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("UpdateTask"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "update_task": { "id": fid("task-1") } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let opts = UpdateTaskOptions::new().with_title("Updated");
        let result = service.update_task(Id::fixture("task-1"), opts).await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_delete_task_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("DeleteTask"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "delete_task": { "id": fid("task-1") } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.delete_task(Id::fixture("task-1"), false).await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_set_current_step_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("MoveToStep"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "move_to_step": { "id": fid("task-1"), "current_step_id": fid("step-2") } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service
            .set_current_step(Id::fixture("task-1"), Id::fixture("step-2"))
            .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_list_tasks_success() {
        let server = MockServer::start().await;

        let mut first_task = gql_task_data("task-1", "First");
        first_task["description"] = json!("Searchable list description");

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("ListTasks"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "tasks": [
                        first_task,
                        gql_task_data("task-2", "Second")
                    ]
                }
            })))
            .mount(&server)
            .await;
        mount_empty_lookups(&server).await;

        let service = create_wiremock_service(&server.uri());
        let tasks = service.list_tasks(&TaskFilter::default()).await.unwrap();

        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].title, "First");
        assert_eq!(
            tasks[0].description.as_deref(),
            Some("Searchable list description")
        );
        assert_eq!(tasks[1].title, "Second");

        let bodies = captured_graphql_bodies(&server).await;
        let query = bodies
            .iter()
            .find(|body| body["query"].as_str().unwrap().contains("ListTasks"))
            .and_then(|body| body["query"].as_str())
            .expect("list_tasks should send a ListTasks request");
        assert!(query.contains("fragment TaskListFields on Task"));
        assert!(query.contains("...TaskListFields"));
        assert!(!query.contains("fragment TaskFields on Task"));
        for detail_field in ["sections", "code_refs", "worktree"] {
            assert!(
                !query.contains(detail_field),
                "list query requested {detail_field}"
            );
        }
    }

    #[tokio::test]
    async fn task_checkouts_ask_for_archived_tasks_and_little_of_each() {
        let server = MockServer::start().await;
        Mock::given(body_string_contains("TaskCheckouts"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": { "tasks": [
                { "id": fid("one"), "key": "VTB-1", "level": "ticket", "archived": true, "worktree": "/w/one" },
                { "id": fid("two"), "key": null, "level": "epic", "archived": false, "worktree": null }
            ] } })))
            .expect(1)
            .mount(&server)
            .await;

        let tasks = create_wiremock_service(&server.uri())
            .list_task_checkouts()
            .await
            .unwrap();

        let checkout =
            |id, key: Option<&str>, level, archived, worktree: Option<&str>| TaskCheckout {
                id: Id::fixture(id),
                key: key.map(|key| key.parse().unwrap()),
                level,
                archived,
                worktree: worktree.map(Into::into),
            };
        assert_eq!(
            tasks,
            [
                checkout("one", Some("VTB-1"), Level::Ticket, true, Some("/w/one")),
                checkout("two", None, Level::Epic, false, None),
            ]
        );
        let bodies = captured_graphql_bodies(&server).await;
        assert_eq!(bodies[0]["variables"]["includeArchived"], json!(true));
        assert!(!bodies[0]["query"].as_str().unwrap().contains("sections"));
    }

    #[tokio::test]
    async fn display_list_preserves_valid_rows_and_reports_each_invalid_id_in_order() {
        let server = MockServer::start().await;
        mount_empty_lookups(&server).await;
        let service = create_wiremock_service(&server.uri());
        let filter = TaskFilter::default();

        for mask in 1..8 {
            let mut rows = Vec::new();
            let mut expected = Vec::new();
            let mut rejected = Vec::new();

            for (index, title) in ["First", "Second", "Third"].into_iter().enumerate() {
                let mut row = gql_task_data(title, title);
                if mask & (1 << index) == 0 {
                    expected.push(title);
                } else {
                    rejected.push(fid(title));
                    match index {
                        0 => row["priority"] = json!("Some(High)"),
                        1 => row["level"] = json!("Some(Epic)"),
                        _ => row["title"] = Value::Null,
                    }
                }
                rows.push(row);
            }

            let _response = Mock::given(body_string_contains("ListTasks"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "data": { "tasks": rows }
                })))
                .mount_as_scoped(&server)
                .await;

            let mut reported = Vec::new();
            let tasks = service
                .list_tasks_for_display(&filter, |id, _| reported.push(id.to_owned()))
                .await
                .unwrap();

            let titles: Vec<_> = tasks.iter().map(|task| task.title.as_str()).collect();
            assert_eq!(titles, expected);
            assert_eq!(reported, rejected);
            assert!(service.list_tasks(&filter).await.is_err());
        }
    }

    #[tokio::test]
    async fn test_list_tasks_with_lookups_preserves_cli_names() {
        let server = MockServer::start().await;

        let mut task_data = gql_task_data("task-1", "Named task");
        task_data["workflow_id"] = json!(fid("workflow-1"));
        task_data["current_step_id"] = json!(fid("step-1"));

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("ListTasks"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "tasks": [task_data] }
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("ListWorkflows"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "workflows": [{
                        "id": fid("workflow-1"),
                        "name": "Implementation",
                        "workflow_steps": [{
                            "id": fid("step-1"),
                            "name": "Review",
                            "step_type": "review",
                            "step_order": 0
                        }]
                    }]
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let tasks = service.list_tasks(&TaskFilter::default()).await.unwrap();

        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].workflow_name.as_deref(), Some("Implementation"));
        assert_eq!(tasks[0].step_name.as_deref(), Some("Review"));
        assert_eq!(tasks[0].workflow_id, Some(Id::fixture("workflow-1")));
        assert_eq!(tasks[0].current_step_id, Some(Id::fixture("step-1")));

        let bodies = captured_graphql_bodies(&server).await;
        assert_eq!(bodies.len(), 2);
        assert!(bodies[0]["query"].as_str().unwrap().contains("ListTasks"));
        assert!(
            bodies[1]["query"]
                .as_str()
                .unwrap()
                .contains("ListWorkflows")
        );
    }

    #[tokio::test]
    async fn test_list_tasks_without_lookups_skips_workflow_query_and_keeps_summary_state() {
        let server = MockServer::start().await;

        let mut task_data = gql_task_data("task-1", "Summary task");
        task_data["workflow_id"] = json!(fid("workflow-1"));
        task_data["current_step_id"] = json!(fid("step-1"));
        task_data["run_controls"] = json!({
            "runnable": false,
            "stoppable": true,
            "disabled_reason_code": "blocked",
            "disabled_reason": "Task has incomplete blockers",
            "active_run": null
        });

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("ListTasks"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "tasks": [task_data] }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let tasks = service
            .list_tasks_without_lookups(&TaskFilter::default())
            .await
            .unwrap();

        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].id, Id::fixture("task-1"));
        assert_eq!(tasks[0].workflow_id, Some(Id::fixture("workflow-1")));
        assert_eq!(tasks[0].current_step_id, Some(Id::fixture("step-1")));
        let controls = tasks[0].run_controls.as_ref().unwrap();
        assert!(!controls.runnable);
        assert!(controls.stoppable);
        assert_eq!(controls.disabled_reason_code.as_deref(), Some("blocked"));

        let bodies = captured_graphql_bodies(&server).await;
        assert_eq!(
            bodies.len(),
            1,
            "no-lookup listing must not fetch workflows"
        );
        let query = bodies[0]["query"].as_str().unwrap();
        assert!(query.contains("ListTasks"));
        assert!(query.contains("...TaskListFields"));
        assert!(!query.contains("fragment TaskFields on Task"));
        assert!(!query.contains("workflows("));
    }

    #[tokio::test]
    async fn test_list_ready_success() {
        let server = MockServer::start().await;
        let mut ready_task = gql_task_data("task-1", "Ready Task");
        ready_task["completed_at"] = json!("2026-01-01T00:00:00Z");

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("ReadyTasks"))
            .and(body_string_contains("completed_at"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "list_ready": [ready_task]
                }
            })))
            .mount(&server)
            .await;
        mount_empty_lookups(&server).await;

        let service = create_wiremock_service(&server.uri());
        let tasks = service.list_ready().await.unwrap();

        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].title, "Ready Task");
        assert!(tasks[0].completed_at.is_some());
    }

    #[tokio::test]
    async fn test_add_dependency_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("CreateTaskDependency"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "create_task_dependency": { "id": fid("dep-1") } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service
            .add_dependency(Id::fixture("task-1"), Id::fixture("task-2"))
            .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_remove_dependency_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("DeleteTaskDependency"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "delete_task_dependency": { "id": fid("dep-1") } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service
            .remove_dependency(Id::fixture("task-1"), Id::fixture("task-2"))
            .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_sync_dependencies_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("SyncTaskDependencies"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "sync_task_dependencies": { "id": fid("task-1") } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let deps = vec![Id::fixture("task-2"), Id::fixture("task-3")];
        let result = service
            .sync_dependencies(Id::fixture("task-1"), &deps)
            .await;

        assert!(result.is_ok());

        let variables = captured_variables(&server).await;
        assert_eq!(variables["task_id"], fid("task-1"));
        assert_eq!(
            variables["depends_on_ids"],
            json!([fid("task-2"), fid("task-3")])
        );
    }

    #[tokio::test]
    async fn test_get_blockers_success() {
        let server = MockServer::start().await;

        let mut task_data = gql_task_data("task-1", "My Task");
        task_data["blockers"] = json!([
            { "id": fid("task-2"), "title": "Blocker", "level": "task" }
        ]);

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("GetTask"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "task": task_data }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let blockers = service.get_blockers(Id::fixture("task-1")).await.unwrap();

        assert_eq!(blockers.len(), 1);
        assert_eq!(blockers[0].id, Id::fixture("task-2"));
    }

    #[tokio::test]
    async fn test_find_path_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("FindPath"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "find_path": [fid("task-1"), fid("task-2"), fid("task-3")] }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let path_result = service
            .find_path(Id::fixture("task-1"), Id::fixture("task-3"))
            .await
            .unwrap();

        assert_eq!(
            path_result,
            Some(vec![
                Id::fixture("task-1"),
                Id::fixture("task-2"),
                Id::fixture("task-3")
            ])
        );
    }

    #[tokio::test]
    async fn test_find_path_empty_returns_none() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("FindPath"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "find_path": [] }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let path_result = service
            .find_path(Id::fixture("task-1"), Id::fixture("task-3"))
            .await
            .unwrap();

        assert_eq!(path_result, None);
    }

    #[tokio::test]
    async fn test_get_children_success() {
        let server = MockServer::start().await;

        let mut task_data = gql_task_data("epic-1", "Epic");
        task_data["children"] = json!([
            { "id": fid("ticket-1"), "title": "Child 1", "level": "ticket", "priority": "high" },
            { "id": fid("ticket-2"), "title": "Child 2", "level": "ticket" }
        ]);

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("GetTask"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "task": task_data }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let children = service.get_children(Id::fixture("epic-1")).await.unwrap();

        assert_eq!(
            children,
            vec![Id::fixture("ticket-1"), Id::fixture("ticket-2")]
        );
    }

    #[tokio::test]
    async fn test_get_dependents_success() {
        let server = MockServer::start().await;

        let mut task_data = gql_task_data("task-1", "My Task");
        task_data["dependents"] = json!([
            { "id": fid("t-1"), "title": "Dep A", "level": "task" },
            { "id": fid("t-3"), "title": "Dep C", "level": "task" }
        ]);

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("GetTask"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "task": task_data }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let dependents = service.get_dependents(Id::fixture("task-1")).await.unwrap();

        assert_eq!(dependents, vec![Id::fixture("t-1"), Id::fixture("t-3")]);
    }

    #[tokio::test]
    async fn test_get_dependencies_success() {
        let server = MockServer::start().await;

        let mut task_data = gql_task_data("task-1", "My Task");
        task_data["blockers"] = json!([
            { "id": fid("blocker-1"), "title": "B1", "level": "task" },
            { "id": fid("blocker-2"), "title": "B2", "level": "task" }
        ]);

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("GetTask"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "task": task_data }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let deps = service
            .get_dependencies(Id::fixture("task-1"))
            .await
            .unwrap();

        assert_eq!(
            deps,
            vec![Id::fixture("blocker-1"), Id::fixture("blocker-2")]
        );
    }

    #[tokio::test]
    async fn test_add_section_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("CreateSection"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "create_section": {
                        "id": fid("sec-new"),
                        "section_type": "checklist_item",
                        "content": "Do this first",
                        "section_order": 1
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let section = Section {
            section_type: SectionType::ChecklistItem,
            content: "Do this first".to_string(),
            order: Some(1),
            done: None,
            done_at: None,
            refs: vec![],
        };
        let result = service.add_section(Id::fixture("task-1"), section).await;

        let created = result.unwrap();
        assert_eq!(created.section_type, SectionType::ChecklistItem);
        assert_eq!(created.content, "Do this first");
        assert_eq!(created.order, Some(1));
    }

    #[tokio::test]
    async fn test_add_section_omits_section_order_when_order_is_none() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("CreateSection"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "create_section": {
                        "id": fid("sec-new"),
                        "section_type": "checklist_item",
                        "content": "Do this next",
                        "section_order": 7
                    }
                }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let section = Section {
            section_type: SectionType::ChecklistItem,
            content: "Do this next".to_string(),
            order: None,
            done: None,
            done_at: None,
            refs: vec![],
        };
        let created = service
            .add_section(Id::fixture("task-1"), section)
            .await
            .unwrap();

        assert_eq!(created.order, Some(7));

        let variables = captured_variables(&server).await;
        assert_eq!(variables["task_id"], fid("task-1"));
        assert_eq!(variables["section_type"], "checklist_item");
        assert_eq!(variables["content"], "Do this next");
        assert!(
            !variables
                .as_object()
                .expect("variables must be an object")
                .contains_key("section_order"),
            "section_order should be omitted when Section.order is None"
        );
    }

    #[tokio::test]
    async fn test_upsert_section_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("UpsertSection"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "upsert_section": {
                    "id": fid("sec-1"),
                    "section_type": "goal",
                    "content": "Updated goal",
                    "section_order": null,
                    "done": null,
                    "done_at": null
                } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let section = Section {
            section_type: SectionType::Goal,
            content: "Updated goal".to_string(),
            order: None,
            done: None,
            done_at: None,
            refs: vec![],
        };
        let result = service
            .upsert_section(Id::fixture("task-1"), section)
            .await
            .unwrap();

        assert_eq!(result.section_type, SectionType::Goal);
        assert_eq!(result.content, "Updated goal");

        let variables = captured_variables(&server).await;
        assert_eq!(variables["task_id"], fid("task-1"));
        assert_eq!(variables["section_type"], "goal");
        assert_eq!(variables["content"], "Updated goal");
    }

    #[tokio::test]
    async fn test_edit_section_by_ordinal_success() {
        let server = MockServer::start().await;

        let mut task_data = gql_task_data("task-1", "Task");
        task_data["sections"] = json!([
            { "id": fid("sec-1"), "section_type": "checklist_item", "content": "old", "section_order": 1 }
        ]);

        // GET_TASK mock
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("GetTask"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "task": task_data }
            })))
            .mount(&server)
            .await;

        // UPDATE_SECTION mock
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("UpdateSection"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "update_section": {
                    "id": fid("sec-1"),
                    "section_type": "checklist_item",
                    "content": "updated content",
                    "section_order": 1,
                    "done": false,
                    "done_at": null
                } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service
            .edit_section_by_ordinal(
                Id::fixture("task-1"),
                SectionType::ChecklistItem,
                1,
                "updated content",
            )
            .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_remove_section_by_ordinal_success() {
        let server = MockServer::start().await;

        let mut task_data = gql_task_data("task-1", "Task");
        task_data["sections"] = json!([
            { "id": fid("sec-1"), "section_type": "constraint", "content": "old", "section_order": 0 }
        ]);

        // GET_TASK mock
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("GetTask"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "task": task_data }
            })))
            .mount(&server)
            .await;

        // DELETE_SECTION mock
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("DeleteSection"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "delete_section": { "id": fid("sec-1") } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service
            .remove_section_by_ordinal(Id::fixture("task-1"), SectionType::Constraint, 0)
            .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_add_code_ref_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("CreateCodeRef"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "create_code_ref": { "id": fid("ref-new") } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let code_ref = CodeRef {
            path: "src/main.rs".to_string(),
            line_start: Some(10),
            line_end: Some(20),
            name: Some("main".to_string()),
            description: None,
        };
        let result = service.add_code_ref(Id::fixture("task-1"), code_ref).await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_remove_code_refs_by_index() {
        let server = MockServer::start().await;

        let mut task_data = gql_task_data("task-1", "Task");
        task_data["code_refs"] = json!([
            { "id": fid("ref-0"), "task_id": fid("task-1"), "path": "a.rs" },
            { "id": fid("ref-1"), "task_id": fid("task-1"), "path": "b.rs" }
        ]);

        // GET_TASK mock
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("GetTask"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "task": task_data }
            })))
            .mount(&server)
            .await;

        // DELETE_CODE_REF mock
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("DeleteCodeRef"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "delete_code_ref": { "id": fid("ref-1") } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service
            .remove_code_refs(Id::fixture("task-1"), Some(vec![1]))
            .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_remove_all_code_refs() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("DeleteTaskCodeRefs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "deleteTaskCodeRefs": { "id": fid("task-1") } }
            })))
            .expect(1)
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.remove_code_refs(Id::fixture("task-1"), None).await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_set_code_refs_preserves_input_order() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("SetCodeRefs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "set_code_refs": [
                    {
                        "id": fid("ref-1"),
                        "task_id": fid("task-1"),
                        "section_id": null,
                        "path": "src/a.rs",
                        "line_start": 10,
                        "line_end": null,
                        "name": null,
                        "description": null,
                        "order_index": 0
                    },
                    {
                        "id": fid("ref-2"),
                        "task_id": fid("task-1"),
                        "section_id": null,
                        "path": "src/b.rs",
                        "line_start": null,
                        "line_end": null,
                        "name": "module",
                        "description": "second",
                        "order_index": 1
                    }
                ] }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let refs = vec![
            CodeRef {
                path: "src/a.rs".to_string(),
                line_start: Some(10),
                line_end: None,
                name: None,
                description: None,
            },
            CodeRef {
                path: "src/b.rs".to_string(),
                line_start: None,
                line_end: None,
                name: Some("module".to_string()),
                description: Some("second".to_string()),
            },
        ];
        let result = service.set_code_refs(Id::fixture("task-1"), &refs).await;

        assert!(result.is_ok());

        let variables = captured_variables(&server).await;
        assert_eq!(variables["task_id"], fid("task-1"));
        assert_eq!(variables["refs"][0]["path"], "src/a.rs");
        assert_eq!(variables["refs"][0]["order"], 0);
        assert_eq!(variables["refs"][1]["path"], "src/b.rs");
        assert_eq!(variables["refs"][1]["order"], 1);
    }

    #[tokio::test]
    async fn test_set_parent_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("UpdateTask"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "update_task": { "id": fid("child-1") } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service
            .set_parent(Id::fixture("child-1"), Id::fixture("parent-1"))
            .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_remove_parent_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("UpdateTask"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "update_task": { "id": fid("child-1") } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.remove_parent(Id::fixture("child-1")).await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_remove_sections_by_type() {
        let server = MockServer::start().await;

        let mut task_data = gql_task_data("task-1", "Task");
        task_data["sections"] = json!([
            { "id": fid("sec-1"), "section_type": "checklist_item", "content": "A", "section_order": 0 },
            { "id": fid("sec-2"), "section_type": "checklist_item", "content": "B", "section_order": 1 },
            { "id": fid("sec-3"), "section_type": "constraint", "content": "C", "section_order": 0 }
        ]);

        // GET_TASK mock
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("GetTask"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "task": task_data }
            })))
            .mount(&server)
            .await;

        // DELETE_SECTION mock
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("DeleteSection"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "delete_section": { "id": fid("sec-1") } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        // Remove only the first step section (index 0)
        let result = service
            .remove_sections(
                Id::fixture("task-1"),
                SectionType::ChecklistItem,
                Some(vec![0]),
            )
            .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_mark_checklist_item_done_success() {
        let server = MockServer::start().await;

        let mut task_data = gql_task_data("task-1", "Task");
        task_data["sections"] = json!([
            { "id": fid("sec-1"), "section_type": "checklist_item", "content": "First", "section_order": 0 },
            { "id": fid("sec-2"), "section_type": "checklist_item", "content": "Second", "section_order": 1 }
        ]);

        // GET_TASK mock
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("GetTask"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "task": task_data }
            })))
            .mount(&server)
            .await;

        // UPDATE_SECTION mock
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("UpdateSection"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "update_section": {
                    "id": fid("sec-1"),
                    "section_type": "checklist_item",
                    "content": "First",
                    "section_order": 0,
                    "done": true,
                    "done_at": "2024-01-01T00:00:00Z"
                } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        // mark_checklist_item_done uses section_order for lookup
        let result = service
            .mark_checklist_item_done(Id::fixture("task-1"), 0)
            .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_toggle_section_done_success() {
        let server = MockServer::start().await;

        let mut task_data = gql_task_data("task-1", "Task");
        task_data["sections"] = json!([
            { "id": fid("sec-1"), "section_type": "checklist_item", "content": "First", "section_order": 0, "done": false }
        ]);

        // GET_TASK mock
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("GetTask"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "task": task_data }
            })))
            .mount(&server)
            .await;

        // UPDATE_SECTION mock
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("UpdateSection"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "update_section": {
                    "id": fid("sec-1"),
                    "section_type": "checklist_item",
                    "content": "First",
                    "section_order": 0,
                    "done": true,
                    "done_at": "2024-01-01T00:00:00Z"
                } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service
            .toggle_section_done(Id::fixture("task-1"), SectionType::ChecklistItem, 0)
            .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_swap_section_orders_parks_first_section_past_the_last_order() {
        let server = MockServer::start().await;

        let mut task_data = gql_task_data("task-1", "Task");
        task_data["sections"] = json!([
            { "id": fid("sec-a"), "section_type": "constraint", "content": "A", "section_order": 0 },
            { "id": fid("sec-b"), "section_type": "constraint", "content": "B", "section_order": 1 },
            { "id": fid("sec-c"), "section_type": "constraint", "content": "C", "section_order": 4 },
            { "id": fid("sec-g"), "section_type": "goal", "content": "G", "section_order": 9 }
        ]);

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("GetTask"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "task": task_data }
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("ReorderSection"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "update_section": { "id": fid("sec-a") } }
            })))
            .expect(3)
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        service
            .swap_section_orders(Id::fixture("task-1"), SectionType::Constraint, 0, 1)
            .await
            .unwrap();

        let reorders: Vec<(String, i64)> = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter_map(|request| {
                let body: Value = serde_json::from_slice(&request.body).ok()?;
                let variables = body.get("variables")?;
                let order = variables.get("section_order")?.as_i64()?;
                Some((variables.get("id")?.as_str()?.to_string(), order))
            })
            .collect();
        assert_eq!(
            reorders,
            vec![(fid("sec-a"), 5), (fid("sec-b"), 0), (fid("sec-a"), 1)]
        );
    }

    #[tokio::test]
    async fn test_append_section_ref_success() {
        let server = MockServer::start().await;

        let mut task_data = gql_task_data("task-1", "Task");
        task_data["sections"] = json!([
            { "id": fid("sec-1"), "section_type": "testing_criterion", "content": "Verify X", "section_order": 0 }
        ]);

        // GET_TASK mock
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("GetTask"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "task": task_data }
            })))
            .mount(&server)
            .await;

        // CREATE_CODE_REF mock
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("CreateCodeRef"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "create_code_ref": { "id": fid("ref-new") } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let code_ref = CodeRef::file("tests/test.rs");
        let result = service
            .append_section_ref(Id::fixture("task-1"), 0, &code_ref)
            .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_delete_task_with_cascade() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("DeleteTask"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "delete_task": { "id": fid("task-1") } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.delete_task(Id::fixture("task-1"), true).await;

        assert!(result.is_ok());
    }

    #[test]
    fn test_filter_to_variables_default_omits_step_id() {
        let service = create_test_client();
        let vars = service.filter_to_variables(&TaskFilter::default());

        assert_eq!(vars["project_id"], json!(fid("test-project")));
        assert!(vars.get("step_id").is_none());
    }

    #[test]
    fn test_filter_to_variables_includes_step_id_when_set() {
        let service = create_test_client();
        let step_uuid = "11111111-2222-3333-4444-555555555555";
        let filter = TaskFilter::new().with_step_id(step_uuid.parse().unwrap());

        let vars = service.filter_to_variables(&filter);

        assert_eq!(vars["step_id"], json!(step_uuid));
    }

    #[test]
    fn test_filter_to_variables_step_id_does_not_set_status() {
        let service = create_test_client();
        let filter =
            TaskFilter::new().with_step_id(Id::fixture("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"));

        let vars = service.filter_to_variables(&filter);

        assert!(vars.get("status").is_none());
    }

    #[test]
    fn test_list_tasks_query_declares_step_id_argument() {
        assert!(crate::queries::tasks::LIST_TASKS.contains("$step_id: Uuid4"));
        assert!(crate::queries::tasks::LIST_TASKS.contains("step_id: $step_id"));
    }

    #[test]
    fn task_deserializes_with_number_and_key_present_and_null() {
        let mut numbered = make_task_response("task-numbered", "Numbered task");
        numbered["number"] = json!(42);
        numbered["key"] = json!("VTB-42");
        let task = decode_task(numbered);
        assert_eq!(task.number, Some(42));
        assert_eq!(
            task.key.as_ref().map(ToString::to_string).as_deref(),
            Some("VTB-42")
        );

        let mut unnumbered = make_task_response("task-unnumbered", "Unnumbered task");
        unnumbered["number"] = Value::Null;
        unnumbered["key"] = Value::Null;
        let task = decode_task(unnumbered);
        assert_eq!(task.number, None);
        assert_eq!(task.key, None);
    }

    #[tokio::test]
    async fn resolve_key_queries_project_scoped_id_only_and_distinguishes_errors() {
        let server = MockServer::start().await;
        let service = create_wiremock_service(&server.uri());
        let expected_id = TaskId::fixture("keyed-task");

        // 1. Success: verifies projectId variable and id-only selection
        {
            let _guard = Mock::given(body_string_contains("taskByKey"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "data": { "taskByKey": { "id": expected_id } }
                })))
                .mount_as_scoped(&server)
                .await;

            let resolved = service.resolve_key("vtb-12").await.unwrap();
            assert_eq!(resolved, expected_id);
        }

        let bodies = captured_graphql_bodies(&server).await;
        let req = bodies
            .iter()
            .find(|body| body["query"].as_str().unwrap_or("").contains("TaskByKey"))
            .expect("resolve_key should send TaskByKey query");
        assert_eq!(req["variables"]["projectId"], json!(fid("test-project")));
        assert_eq!(req["variables"]["key"], json!("vtb-12"));
        let query = req["query"].as_str().unwrap();
        assert!(!query.contains("...TaskFields"));
        assert!(!query.contains("title"));

        // 2. Not found
        {
            let _guard = Mock::given(body_string_contains("taskByKey"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "data": { "taskByKey": null },
                    "errors": [{
                        "message": "task with key 'VTB-99' not found",
                        "path": ["taskByKey"]
                    }]
                })))
                .mount_as_scoped(&server)
                .await;

            let err = service
                .resolve_key("VTB-99")
                .await
                .expect_err("missing key should return TaskNotFound");
            assert!(
                matches!(err, ServiceError::TaskNotFound { ref task_id } if task_id == "VTB-99"),
                "expected TaskNotFound for VTB-99, got {err:?}"
            );
        }

        // 3. Invalid key
        {
            let _guard = Mock::given(body_string_contains("taskByKey"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "data": { "taskByKey": null },
                    "errors": [{
                        "message": "invalid task key 'VTB': expected PREFIX-NUMBER such as VTB-1",
                        "path": ["taskByKey"]
                    }]
                })))
                .mount_as_scoped(&server)
                .await;

            let err = service
                .resolve_key("VTB")
                .await
                .expect_err("malformed key should return InvalidTaskKey");
            assert!(
                matches!(err, ServiceError::InvalidTaskKey { ref key, ref message }
                    if key == "VTB" && message.contains("expected PREFIX-NUMBER")),
                "expected InvalidTaskKey for VTB, got {err:?}"
            );
        }

        // 4. Transport/API errors are preserved, not collapsed to TaskNotFound
        {
            let _guard = Mock::given(body_string_contains("taskByKey"))
                .respond_with(ResponseTemplate::new(503).set_body_string("backend unavailable"))
                .mount_as_scoped(&server)
                .await;

            let err = service
                .resolve_key("VTB-12")
                .await
                .expect_err("HTTP 503 should propagate as ApiError");
            assert!(
                matches!(err, ServiceError::ApiError { status: 503, .. }),
                "expected ApiError(503), got {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn detail_list_and_summary_deserialize_present_and_null_task_keys() {
        let server = MockServer::start().await;
        mount_empty_lookups(&server).await;
        let service = create_wiremock_service(&server.uri());

        let mut detail_row = gql_task_data("detail-1", "Detail Task");
        detail_row["number"] = json!(7);
        detail_row["key"] = json!("VTB-7");

        let mut summary_row = gql_task_data("summary-1", "Summary Task");
        summary_row["number"] = Value::Null;
        summary_row["key"] = Value::Null;

        let mut list_row_keyed = gql_task_data("list-1", "Keyed List Task");
        list_row_keyed["number"] = json!(8);
        list_row_keyed["key"] = json!("VTB-8");

        let mut list_row_null = gql_task_data("list-2", "Unkeyed List Task");
        list_row_null["number"] = Value::Null;
        list_row_null["key"] = Value::Null;

        let _detail = Mock::given(body_string_contains("GetTask("))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "task": detail_row }
            })))
            .mount_as_scoped(&server)
            .await;
        let _summary = Mock::given(body_string_contains("GetTaskSummary"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "task": summary_row }
            })))
            .mount_as_scoped(&server)
            .await;
        let _list = Mock::given(body_string_contains("ListTasks"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "tasks": [list_row_keyed, list_row_null] }
            })))
            .mount_as_scoped(&server)
            .await;

        let detail = service.get_task(TaskId::fixture("detail-1")).await.unwrap();
        assert_eq!(detail.number, Some(7));
        assert_eq!(
            detail.key.as_ref().map(ToString::to_string).as_deref(),
            Some("VTB-7")
        );

        let summary = service
            .get_task_summary(TaskId::fixture("summary-1"))
            .await
            .unwrap();
        assert_eq!(summary.number, None);
        assert_eq!(summary.key, None);

        let listed = service.list_tasks(&TaskFilter::default()).await.unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].number, Some(8));
        assert_eq!(
            listed[0].key.as_ref().map(ToString::to_string).as_deref(),
            Some("VTB-8")
        );
        assert_eq!(listed[1].number, None);
        assert_eq!(listed[1].key, None);
    }
}
