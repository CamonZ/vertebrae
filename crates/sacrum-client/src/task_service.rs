//! TaskService implementation for Sacrum GraphQL API
//!
//! Implements the TaskService trait by making GraphQL calls to the Sacrum API.
//! Uses the GraphqlClient for all communication.

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use vertebrae_core::error::{ServiceError, ServiceResult};
use vertebrae_core::models::{
    BlockerNode, CodeRef, Section, SectionType, StepType, Task, TaskFilter, TaskRun,
};
use vertebrae_core::service::{CreateTaskOptions, TaskService, TaskShowBundle, UpdateTaskOptions};
use vertebrae_core::workflow_service::WorkflowInfo;

use crate::client::{GraphqlClient, IdOnly, with_fragments};
use crate::queries::executions::TASK_RUN_FIELDS;
use crate::queries::tasks;
use crate::queries::workflows as wf_queries;
use crate::workflow_service::WorkflowWithStepSummaries;
use vertebrae_core::{StepId, TaskId, WorkflowId};

/// Display-only task title.
#[derive(Debug, Deserialize)]
struct TaskTitle {
    title: String,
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

/// TaskService implementation for Sacrum GraphQL client
pub struct SacrumTaskService {
    client: GraphqlClient,
}

impl SacrumTaskService {
    /// Create a new SacrumTaskService
    pub fn new(client: GraphqlClient) -> Self {
        Self { client }
    }

    /// Fetch all workflows (with embedded steps) in a single query and return
    /// workflow_id → workflow_name, step_id → step_name, and step_id → step_type maps.
    async fn fetch_lookups(
        &self,
    ) -> ServiceResult<(
        HashMap<WorkflowId, String>,
        HashMap<StepId, String>,
        HashMap<StepId, StepType>,
    )> {
        let query = with_fragments(wf_queries::LIST_WORKFLOWS, &[wf_queries::WORKFLOW_FIELDS]);
        let variables = json!({ "project_id": self.client.project_id });
        let workflows: Vec<WorkflowWithStepSummaries> =
            self.client.execute(&query, variables, "workflows").await?;

        Ok(Self::lookups_from_workflows(&workflows))
    }

    pub(crate) fn lookups_from_workflows(
        workflows: &[WorkflowWithStepSummaries],
    ) -> (
        HashMap<WorkflowId, String>,
        HashMap<StepId, String>,
        HashMap<StepId, StepType>,
    ) {
        let mut workflow_names = HashMap::new();
        let mut step_names = HashMap::new();
        let mut step_types = HashMap::new();

        for wf in workflows {
            for step in &wf.workflow_steps {
                step_names.insert(step.id, step.name.clone());
                if let Some(step_type) = step.step_type.as_deref() {
                    step_types.insert(step.id, StepType::from_wire_str(step_type));
                }
            }
            if let Some(id) = &wf.workflow.id {
                workflow_names.insert(*id, wf.workflow.name.clone());
            }
        }

        (workflow_names, step_names, step_types)
    }

    fn workflow_info(
        workflow: &WorkflowWithStepSummaries,
        current_step_id: Option<StepId>,
    ) -> ServiceResult<WorkflowInfo> {
        let mut steps = workflow.workflow_steps.clone();
        steps.sort_by_key(|step| step.step_order);
        let total_steps = steps.len();
        let current_step_index = current_step_id
            .and_then(|id| steps.iter().position(|step| step.id == id))
            .unwrap_or(0);

        let current_step_name = current_step_id
            .and_then(|id| steps.iter().find(|step| step.id == id))
            .map(|step| step.name.clone())
            .unwrap_or_default();

        Ok(WorkflowInfo {
            id: workflow.id()?,
            name: workflow.workflow.name.clone(),
            current_step_id,
            current_step_name,
            current_step_index,
            total_steps,
            prev_step_name: current_step_index
                .checked_sub(1)
                .and_then(|index| steps.get(index))
                .map(|step| step.name.clone()),
            next_step_name: steps
                .get(current_step_index + 1)
                .map(|step| step.name.clone()),
        })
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
        fn lookup<K: Eq + std::hash::Hash>(
            names: Option<&HashMap<K, String>>,
            id: Option<&K>,
        ) -> Option<String> {
            id.and_then(|id| names.and_then(|names| names.get(id).cloned()))
        }
        task.workflow_name = lookup(workflow_names, task.workflow_id.as_ref());
        task.step_name = lookup(step_names, task.current_step_id.as_ref());
        task.step_type = task
            .current_step_id
            .as_ref()
            .and_then(|id| step_types.and_then(|types| types.get(id).cloned()));
        if !task.blockers.is_empty() {
            task.dependency_ids = task.blockers.iter().map(|b| b.id).collect();
        }
        for related in task
            .blockers
            .iter_mut()
            .chain(task.dependents.iter_mut())
            .chain(task.children.iter_mut())
        {
            Self::hydrate_task(related, workflow_names, step_names, step_types);
        }
    }

    fn hydrated(
        mut task: Task,
        workflow_names: Option<&HashMap<WorkflowId, String>>,
        step_names: Option<&HashMap<StepId, String>>,
        step_types: Option<&HashMap<StepId, StepType>>,
    ) -> Task {
        Self::hydrate_task(&mut task, workflow_names, step_names, step_types);
        task
    }

    /// Fetch a single task by ID with its relationships, unhydrated.
    async fn fetch_task(&self, id: TaskId) -> ServiceResult<Task> {
        let query = with_fragments(tasks::GET_TASK, &[tasks::TASK_FIELDS]);
        let variables = json!({ "id": id });
        Ok(self.client.execute(&query, variables, "task").await?)
    }

    /// Fetch a task together with the row IDs of its sections and code
    /// references, decoded from the same response.
    async fn fetch_task_with_row_ids(&self, id: TaskId) -> ServiceResult<(Task, TaskRowIds)> {
        let query = with_fragments(tasks::GET_TASK, &[tasks::TASK_FIELDS]);
        let variables = json!({ "id": id });
        let value: Value = self.client.execute(&query, variables, "task").await?;
        let decode_error =
            |e: serde_json::Error| ServiceError::validation_failed(format!("Invalid task: {e}"));
        let rows = TaskRowIds::deserialize(&value).map_err(decode_error)?;
        let task = Task::deserialize(value).map_err(decode_error)?;
        Ok((task, rows))
    }

    async fn fetch_task_summary(&self, id: TaskId) -> ServiceResult<Task> {
        let query = with_fragments(tasks::GET_TASK_SUMMARY, &[tasks::TASK_SUMMARY_FIELDS]);
        let variables = json!({ "id": id });
        Ok(self.client.execute(&query, variables, "task").await?)
    }

    /// Build GraphQL variables from a TaskFilter
    fn filter_to_variables(&self, filter: &TaskFilter) -> Value {
        let mut variables = json!({
            "project_id": self.client.project_id,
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

    async fn fetch_task_list(&self, filter: &TaskFilter) -> ServiceResult<Vec<Task>> {
        let variables = self.filter_to_variables(filter);
        let query = with_fragments(tasks::LIST_TASKS, &[tasks::TASK_LIST_FIELDS]);
        Ok(self.client.execute(&query, variables, "tasks").await?)
    }

    async fn list_tasks_with_optional_lookups(
        &self,
        filter: &TaskFilter,
        workflow_names: Option<&HashMap<WorkflowId, String>>,
        step_names: Option<&HashMap<StepId, String>>,
        step_types: Option<&HashMap<StepId, StepType>>,
    ) -> ServiceResult<Vec<Task>> {
        Ok(self
            .fetch_task_list(filter)
            .await?
            .into_iter()
            .map(|task| Self::hydrated(task, workflow_names, step_names, step_types))
            .collect())
    }
}

#[async_trait]
impl TaskService for SacrumTaskService {
    async fn create_task(&self, options: CreateTaskOptions) -> ServiceResult<TaskId> {
        if options.title.trim().is_empty() {
            return Err(ServiceError::validation_failed("Title cannot be empty"));
        }

        let level_str = options.level.as_ref().map(|l| l.as_str().to_string());
        let priority_str = options.priority.as_ref().map(|p| p.as_str().to_string());

        let mut variables = json!({
            "project_id": self.client.project_id,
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
            .client
            .execute(tasks::CREATE_TASK, variables, "create_task")
            .await?;

        let task_id = result.id;

        // If there are dependencies, set them atomically after creation.
        if !options.depends_on.is_empty() {
            self.sync_dependencies(task_id, &options.depends_on).await?;
        }

        Ok(task_id)
    }

    async fn get_task(&self, id: TaskId) -> ServiceResult<Task> {
        let task = self.fetch_task(id).await?;

        // Fetch lookups to resolve workflow_name and step_name
        let (workflow_names, step_names, step_types) =
            self.fetch_lookups().await.unwrap_or_default();

        Ok(Self::hydrated(
            task,
            Some(&workflow_names),
            Some(&step_names),
            Some(&step_types),
        ))
    }

    async fn get_task_without_lookups(&self, id: TaskId) -> ServiceResult<Task> {
        Ok(Self::hydrated(self.fetch_task(id).await?, None, None, None))
    }

    async fn get_task_summary(&self, id: TaskId) -> ServiceResult<Task> {
        let task = self.fetch_task_summary(id).await?;

        let (workflow_names, step_names, step_types) =
            self.fetch_lookups().await.unwrap_or_default();

        Ok(Self::hydrated(
            task,
            Some(&workflow_names),
            Some(&step_names),
            Some(&step_types),
        ))
    }

    async fn get_task_title(&self, id: TaskId) -> ServiceResult<String> {
        let variables = json!({ "id": id });
        let response: TaskTitle = self
            .client
            .execute(tasks::GET_TASK_TITLE, variables, "task")
            .await?;
        Ok(response.title)
    }

    async fn get_task_titles(&self, ids: &[TaskId]) -> ServiceResult<Vec<(TaskId, String)>> {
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
            .client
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

    async fn get_task_show_bundle(&self, id: TaskId) -> ServiceResult<Option<TaskShowBundle>> {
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
            "project_id": self.client.project_id,
            "task_id": id,
            "parent_id": parent_id,
            "include_parent": include_parent,
            "workflow_id": workflow_id,
            "include_workflow": include_workflow,
        });

        let related: ShowTaskRelated = self.client.execute_compound(&query, variables).await?;
        let (workflow_names, step_names, step_types) =
            Self::lookups_from_workflows(&related.workflows);
        let hydrate = |task| {
            Self::hydrated(
                task,
                Some(&workflow_names),
                Some(&step_names),
                Some(&step_types),
            )
        };

        let task = hydrate(task);
        let parent = related.parent.map(hydrate);
        let workflow = related
            .workflow
            .as_ref()
            .map(|workflow| Self::workflow_info(workflow, task.current_step_id))
            .transpose()?;

        Ok(Some(TaskShowBundle {
            task,
            parent,
            workflow,
            run_history: related.task_runs,
        }))
    }

    async fn resolve_short_id(&self, prefix: &str) -> ServiceResult<TaskId> {
        let variables = json!({
            "project_id": self.client.project_id,
            "prefix": prefix,
        });

        let response: IdOnly<TaskId> = self
            .client
            .execute(tasks::RESOLVE_SHORT_ID, variables, "resolveShortId")
            .await
            .map_err(|_| ServiceError::task_not_found(prefix))?;

        Ok(response.id)
    }

    async fn update_task(&self, id: TaskId, options: UpdateTaskOptions) -> ServiceResult<()> {
        let mut variables = json!({ "id": id });

        if let Some(ref title) = options.title {
            variables["title"] = json!(title);
        }

        if let Some(ref desc_opt) = options.description {
            match desc_opt {
                Some(desc) => variables["description"] = json!(desc),
                None => variables["description"] = Value::Null,
            }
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

        if let Some(ref parent_opt) = options.parent_id {
            match parent_opt {
                Some(parent_id) => variables["parent_id"] = json!(parent_id),
                None => variables["parent_id"] = Value::Null,
            }
        }

        if let Some(ref worktree_opt) = options.worktree {
            match worktree_opt {
                Some(worktree) => variables["worktree"] = json!(worktree),
                None => variables["worktree"] = Value::Null,
            }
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

        self.client
            .execute_void(tasks::UPDATE_TASK, variables)
            .await?;
        Ok(())
    }

    async fn set_current_step(&self, task_id: TaskId, step_id: StepId) -> ServiceResult<()> {
        let variables = json!({
            "task_id": task_id,
            "step_id": step_id,
        });
        self.client
            .execute_void(tasks::MOVE_TO_STEP, variables)
            .await?;
        Ok(())
    }

    async fn advance_to_step(&self, task_id: TaskId, step_id: StepId) -> ServiceResult<()> {
        let variables = json!({
            "task_id": task_id,
            "step_id": step_id,
        });
        self.client
            .execute_void(tasks::ADVANCE_TO_STEP, variables)
            .await?;
        Ok(())
    }

    async fn delete_task(&self, id: TaskId, cascade: bool) -> ServiceResult<()> {
        let variables = json!({
            "id": id,
            "cascade": cascade,
        });
        self.client
            .execute_void(tasks::DELETE_TASK, variables)
            .await?;
        Ok(())
    }

    async fn task_exists(&self, id: TaskId) -> ServiceResult<bool> {
        match self.fetch_task(id).await {
            Ok(_) => Ok(true),
            Err(ServiceError::TaskNotFound { task_id: _ }) => Ok(false),
            Err(e) => Err(e),
        }
    }

    async fn list_tasks(&self, filter: &TaskFilter) -> ServiceResult<Vec<Task>> {
        let tasks = self.fetch_task_list(filter).await?;

        // Fetch lookups once for all tasks
        let (workflow_names, step_names, step_types) =
            self.fetch_lookups().await.unwrap_or_default();

        Ok(tasks
            .into_iter()
            .map(|task| {
                Self::hydrated(
                    task,
                    Some(&workflow_names),
                    Some(&step_names),
                    Some(&step_types),
                )
            })
            .collect())
    }

    async fn list_tasks_without_lookups(&self, filter: &TaskFilter) -> ServiceResult<Vec<Task>> {
        self.list_tasks_with_optional_lookups(filter, None, None, None)
            .await
    }

    async fn list_tasks_with_lookups(
        &self,
        filter: &TaskFilter,
        workflow_names: Option<&HashMap<WorkflowId, String>>,
        step_names: Option<&HashMap<StepId, String>>,
        step_types: Option<&HashMap<StepId, StepType>>,
    ) -> ServiceResult<Vec<Task>> {
        self.list_tasks_with_optional_lookups(filter, workflow_names, step_names, step_types)
            .await
    }

    async fn list_ready(&self) -> ServiceResult<Vec<Task>> {
        let query = with_fragments(tasks::READY_TASKS, &[tasks::READY_TASK_FIELDS]);
        let variables = json!({
            "project_id": self.client.project_id,
        });

        let tasks: Vec<Task> = self.client.execute(&query, variables, "list_ready").await?;

        // Fetch lookups once for all tasks
        let (workflow_names, step_names, step_types) =
            self.fetch_lookups().await.unwrap_or_default();

        Ok(tasks
            .into_iter()
            .map(|task| {
                Self::hydrated(
                    task,
                    Some(&workflow_names),
                    Some(&step_names),
                    Some(&step_types),
                )
            })
            .collect())
    }

    async fn set_parent(&self, child_id: TaskId, parent_id: TaskId) -> ServiceResult<()> {
        let variables = json!({
            "id": child_id,
            "parent_id": parent_id,
        });
        self.client
            .execute_void(tasks::UPDATE_TASK, variables)
            .await?;
        Ok(())
    }

    async fn remove_parent(&self, child_id: TaskId) -> ServiceResult<()> {
        let variables = json!({
            "id": child_id,
            "parent_id": Value::Null,
        });
        self.client
            .execute_void(tasks::UPDATE_TASK, variables)
            .await?;
        Ok(())
    }

    async fn add_dependency(&self, task_id: TaskId, depends_on_id: TaskId) -> ServiceResult<()> {
        let variables = json!({
            "task_id": task_id,
            "depends_on_id": depends_on_id,
        });
        self.client
            .execute_void(tasks::CREATE_DEPENDENCY, variables)
            .await?;
        Ok(())
    }

    async fn remove_dependency(&self, task_id: TaskId, depends_on_id: TaskId) -> ServiceResult<()> {
        let variables = json!({
            "task_id": task_id,
            "depends_on_id": depends_on_id,
        });
        self.client
            .execute_void(tasks::DELETE_DEPENDENCY, variables)
            .await?;
        Ok(())
    }

    async fn sync_dependencies(
        &self,
        task_id: TaskId,
        depends_on_ids: &[TaskId],
    ) -> ServiceResult<()> {
        let variables = json!({
            "task_id": task_id,
            "depends_on_ids": depends_on_ids,
        });
        self.client
            .execute_void(tasks::SYNC_TASK_DEPENDENCIES, variables)
            .await?;
        Ok(())
    }

    async fn get_blockers(&self, id: TaskId) -> ServiceResult<Vec<BlockerNode>> {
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

    async fn get_incomplete_blockers_with_details(&self, id: TaskId) -> ServiceResult<Vec<Task>> {
        let task = self.get_task(id).await?;
        Ok(task
            .blockers
            .into_iter()
            .filter(|blocker| blocker.completed_at.is_none())
            .collect())
    }

    async fn find_path(
        &self,
        from_id: TaskId,
        to_id: TaskId,
    ) -> ServiceResult<Option<Vec<TaskId>>> {
        let variables = json!({
            "from_id": from_id,
            "to_id": to_id,
        });
        let path: Vec<TaskId> = self
            .client
            .execute(tasks::FIND_PATH, variables, "find_path")
            .await?;
        if path.is_empty() {
            Ok(None)
        } else {
            Ok(Some(path))
        }
    }

    async fn get_parent(&self, task_id: TaskId) -> ServiceResult<Option<TaskId>> {
        Ok(self.fetch_task(task_id).await?.parent_id)
    }

    async fn get_children(&self, task_id: TaskId) -> ServiceResult<Vec<TaskId>> {
        // Use GET_TASK which returns nested children
        let task = self.fetch_task(task_id).await?;
        Ok(task.children.into_iter().map(|c| c.id).collect())
    }

    async fn get_dependencies(&self, task_id: TaskId) -> ServiceResult<Vec<TaskId>> {
        let task = self.fetch_task(task_id).await?;
        Ok(task.blockers.into_iter().map(|b| b.id).collect())
    }

    async fn get_dependents(&self, task_id: TaskId) -> ServiceResult<Vec<TaskId>> {
        let task = self.fetch_task(task_id).await?;
        Ok(task.dependents.into_iter().map(|d| d.id).collect())
    }

    async fn add_section(&self, id: TaskId, section: Section) -> ServiceResult<Section> {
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
            .client
            .execute(
                tasks::CREATE_SECTION,
                Value::Object(variables),
                "create_section",
            )
            .await?)
    }

    async fn upsert_section(&self, id: TaskId, section: Section) -> ServiceResult<Section> {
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
            .client
            .execute(
                tasks::UPSERT_SECTION,
                Value::Object(variables),
                "upsert_section",
            )
            .await?)
    }

    async fn remove_sections(
        &self,
        id: TaskId,
        section_type: SectionType,
        indices: Option<Vec<usize>>,
    ) -> ServiceResult<()> {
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
                        self.client
                            .execute_void(tasks::DELETE_SECTION, vars)
                            .await?;
                    }
                }
            }
            None => {
                // Remove all sections of this type
                for section in matching_sections {
                    let vars = json!({ "id": section.id });
                    self.client
                        .execute_void(tasks::DELETE_SECTION, vars)
                        .await?;
                }
            }
        }
        Ok(())
    }

    async fn edit_section_by_ordinal(
        &self,
        task_id: TaskId,
        section_type: SectionType,
        ordinal: u32,
        new_content: &str,
    ) -> ServiceResult<Section> {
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
            .client
            .execute(tasks::UPDATE_SECTION, variables, "update_section")
            .await?)
    }

    async fn remove_section_by_ordinal(
        &self,
        task_id: TaskId,
        section_type: SectionType,
        ordinal: u32,
    ) -> ServiceResult<Section> {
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
        self.client
            .execute_void(tasks::DELETE_SECTION, variables)
            .await?;
        Ok(removed)
    }

    async fn mark_checklist_item_done(
        &self,
        id: TaskId,
        section_order: u32,
    ) -> ServiceResult<Section> {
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
            .client
            .execute(tasks::UPDATE_SECTION, variables, "update_section")
            .await?)
    }

    async fn toggle_checklist_item_done(
        &self,
        id: TaskId,
        section_order: u32,
    ) -> ServiceResult<Section> {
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

        let currently_done = section.done.unwrap_or(false);
        let new_done = !currently_done;

        let mut variables = json!({
            "id": section.id,
            "done": new_done,
        });

        if new_done {
            let now = chrono::Utc::now().to_rfc3339();
            variables["done_at"] = json!(now);
        } else {
            variables["done_at"] = Value::Null;
        }

        Ok(self
            .client
            .execute(tasks::UPDATE_SECTION, variables, "update_section")
            .await?)
    }

    async fn add_code_ref(&self, id: TaskId, code_ref: CodeRef) -> ServiceResult<()> {
        let variables = json!({
            "task_id": id,
            "path": code_ref.path,
            "line_start": code_ref.line_start,
            "line_end": code_ref.line_end,
            "name": code_ref.name,
            "description": code_ref.description,
        });
        self.client
            .execute_void(tasks::CREATE_CODE_REF, variables)
            .await?;
        Ok(())
    }

    async fn remove_code_refs(&self, id: TaskId, indices: Option<Vec<usize>>) -> ServiceResult<()> {
        match indices {
            Some(indices) => {
                let (_, rows) = self.fetch_task_with_row_ids(id).await?;
                for idx in indices {
                    if let Some(code_ref) = rows.code_refs.get(idx) {
                        let variables = json!({ "id": code_ref.id });
                        self.client
                            .execute_void(tasks::DELETE_CODE_REF, variables)
                            .await?;
                    }
                }
            }
            None => {
                let variables = json!({ "task_id": id });
                self.client
                    .execute_void(tasks::DELETE_TASK_CODE_REFS, variables)
                    .await?;
            }
        }
        Ok(())
    }

    async fn set_code_refs(&self, id: TaskId, code_refs: &[CodeRef]) -> ServiceResult<()> {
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
            .client
            .execute(tasks::SET_CODE_REFS, variables, "set_code_refs")
            .await?;
        Ok(())
    }

    async fn append_ref(&self, id: TaskId, code_ref: &CodeRef) -> ServiceResult<()> {
        self.add_code_ref(id, code_ref.clone()).await
    }

    async fn append_section_ref(
        &self,
        id: TaskId,
        section_index: usize,
        code_ref: &CodeRef,
    ) -> ServiceResult<()> {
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
        self.client
            .execute_void(tasks::CREATE_CODE_REF, variables)
            .await?;
        Ok(())
    }

    async fn assign_workflow(&self, task_id: TaskId, workflow_id: WorkflowId) -> ServiceResult<()> {
        let variables = json!({
            "task_id": task_id,
            "workflow_id": workflow_id,
        });
        self.client
            .execute_void(tasks::ASSIGN_WORKFLOW, variables)
            .await?;
        Ok(())
    }

    async fn unassign_workflow(&self, task_id: TaskId) -> ServiceResult<()> {
        let variables = json!({ "task_id": task_id });
        self.client
            .execute_void(tasks::UNASSIGN_WORKFLOW, variables)
            .await?;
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
        SacrumTaskService::hydrated(
            serde_json::from_value(value).expect("task decodes"),
            None,
            None,
            None,
        )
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

        let info =
            SacrumTaskService::workflow_info(&workflow, Some(Id::fixture("step-2"))).unwrap();

        assert_eq!(info.current_step_index, 1);
        assert_eq!(info.current_step_name, "In Progress");
        assert_eq!(info.prev_step_name.as_deref(), Some("Backlog"));
        assert_eq!(info.next_step_name.as_deref(), Some("Done"));
    }

    #[test]
    fn hydrate_task_resolves_step_type_from_workflow_lookups() {
        let workflow = workflow_response_with_steps(vec![step_summary(
            "step-route",
            "Review",
            Some("route"),
            0,
        )]);
        let (workflow_names, step_names, step_types) =
            SacrumTaskService::lookups_from_workflows(&[workflow]);
        let mut response = make_task_response("task-review", "Review task");
        response["workflow_id"] = json!(fid("wf-1"));
        response["current_step_id"] = json!(fid("step-route"));
        let mut blocker = make_task_response("blocker", "Blocker");
        blocker["workflow_id"] = json!(fid("wf-1"));
        blocker["current_step_id"] = json!(fid("step-route"));
        response["blockers"] = json!([blocker]);

        let task = SacrumTaskService::hydrated(
            serde_json::from_value(response).unwrap(),
            Some(&workflow_names),
            Some(&step_names),
            Some(&step_types),
        );

        assert_eq!(task.workflow_name.as_deref(), Some("Workflow"));
        assert_eq!(task.step_name.as_deref(), Some("Review"));
        assert_eq!(task.step_type, Some(StepType::Route));
        assert_eq!(task.blockers[0].step_name.as_deref(), Some("Review"));
        assert_eq!(task.blockers[0].step_type, Some(StepType::Route));
    }

    #[test]
    fn test_new_creates_service() {
        let client = create_test_client();
        let service = SacrumTaskService::new(client);
        assert!(!service.client.project_id().is_empty());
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
    fn test_multiple_service_instances() {
        let client1 = create_test_client();
        let client2 = create_test_client();

        let service1 = SacrumTaskService::new(client1);
        let service2 = SacrumTaskService::new(client2);

        assert_eq!(service1.client.project_id(), service2.client.project_id());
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

    fn create_wiremock_service(server_url: &str) -> SacrumTaskService {
        let client = GraphqlClient::new(crate::config::SacrumConfig::new(
            server_url.to_string(),
            "test-token".to_string(),
            fid("test-project"),
        ));
        SacrumTaskService::new(client)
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
        assert!(bodies[0]["query"].as_str().unwrap().contains("ListTasks"));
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
    async fn test_assign_workflow_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("AssignWorkflow"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "assign_workflow": { "id": fid("task-1"), "workflow_id": fid("wf-1"), "current_step_id": fid("step-1") } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service
            .assign_workflow(Id::fixture("task-1"), Id::fixture("wf-1"))
            .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_unassign_workflow_success() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("UnassignWorkflow"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "unassign_workflow": { "id": fid("task-1") } }
            })))
            .mount(&server)
            .await;

        let service = create_wiremock_service(&server.uri());
        let result = service.unassign_workflow(Id::fixture("task-1")).await;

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
    async fn test_toggle_checklist_item_done_success() {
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
            .toggle_checklist_item_done(Id::fixture("task-1"), 0)
            .await;

        assert!(result.is_ok());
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
        let service = SacrumTaskService::new(create_test_client());
        let vars = service.filter_to_variables(&TaskFilter::default());

        assert_eq!(vars["project_id"], json!(fid("test-project")));
        assert!(vars.get("step_id").is_none());
    }

    #[test]
    fn test_filter_to_variables_includes_step_id_when_set() {
        let service = SacrumTaskService::new(create_test_client());
        let step_uuid = "11111111-2222-3333-4444-555555555555";
        let filter = TaskFilter::new().with_step_id(step_uuid.parse().unwrap());

        let vars = service.filter_to_variables(&filter);

        assert_eq!(vars["step_id"], json!(step_uuid));
    }

    #[test]
    fn test_filter_to_variables_step_id_does_not_set_status() {
        let service = SacrumTaskService::new(create_test_client());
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
}
