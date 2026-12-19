use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{Value, json};
use vertebrae_core::error::{ServiceError, ServiceResult};
use vertebrae_core::models::{
    BlockerNode, CodeRef, Level, Priority, Section, SectionType, StepType, Task, TaskFilter,
    TaskRun,
};
use vertebrae_core::service::{CreateTaskOptions, TaskShowBundle, UpdateTaskOptions};
use vertebrae_core::{StepId, TaskId, WorkflowId};

use crate::client::{GraphqlClient, IdOnly, Vars};
use crate::hydration::{WorkflowIndex, WorkflowWithStepSummaries, hydrate_task};
use crate::queries::executions::TASK_RUN_FIELDS;
use crate::queries::tasks;
use crate::queries::workflows as wf_queries;

#[derive(Debug, Deserialize)]
struct TaskTitle {
    title: String,
}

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

fn section_not_found(section_type: &SectionType, ordinal: u32) -> ServiceError {
    ServiceError::validation_failed(format!(
        "Section {} with order {ordinal} not found",
        section_type.as_str()
    ))
}

fn section_variables(task_id: TaskId, section: &Section) -> Value {
    Vars::new()
        .set("task_id", task_id)
        .set("section_type", section.section_type.as_str())
        .set("content", &section.content)
        .set("done", section.done)
        .opt("section_order", section.order)
        .into_value()
}

fn code_ref_variables(
    owner_key: &str,
    owner_id: impl serde::Serialize,
    code_ref: &CodeRef,
) -> Value {
    Vars::new()
        .set(owner_key, owner_id)
        .set("path", &code_ref.path)
        .set("line_start", code_ref.line_start)
        .set("line_end", code_ref.line_end)
        .set("name", &code_ref.name)
        .set("description", &code_ref.description)
        .into_value()
}

impl GraphqlClient {
    async fn fetch_lookups(&self) -> WorkflowIndex {
        WorkflowIndex::new(self.fetch_workflows().await.unwrap_or_default())
    }

    pub fn hydrate_task(
        task: &mut Task,
        workflow_names: Option<&HashMap<WorkflowId, String>>,
        step_names: Option<&HashMap<StepId, String>>,
        step_types: Option<&HashMap<StepId, StepType>>,
    ) {
        hydrate_task(task, workflow_names, step_names, step_types);
    }

    async fn fetch_task(&self, id: TaskId) -> ServiceResult<Task> {
        Ok(self
            .execute_with_fragments(
                tasks::GET_TASK,
                &[tasks::TASK_FIELDS],
                json!({ "id": id }),
                "task",
            )
            .await?)
    }

    async fn fetch_task_with_row_ids(&self, id: TaskId) -> ServiceResult<(Task, TaskRowIds)> {
        let value: Value = self
            .execute_with_fragments(
                tasks::GET_TASK,
                &[tasks::TASK_FIELDS],
                json!({ "id": id }),
                "task",
            )
            .await?;

        let decode_error =
            |e: serde_json::Error| ServiceError::validation_failed(format!("Invalid task: {e}"));
        let rows = TaskRowIds::deserialize(&value).map_err(decode_error)?;
        let task = Task::deserialize(value).map_err(decode_error)?;

        Ok((task, rows))
    }

    async fn fetch_task_summary(&self, id: TaskId) -> ServiceResult<Task> {
        Ok(self
            .execute_with_fragments(
                tasks::GET_TASK_SUMMARY,
                &[tasks::TASK_SUMMARY_FIELDS],
                json!({ "id": id }),
                "task",
            )
            .await?)
    }

    fn filter_to_variables(&self, filter: &TaskFilter) -> Value {
        Vars::new()
            .set("project_id", &self.project_id)
            .opt("level", filter.levels.first().map(Level::as_str))
            .opt("priority", filter.priorities.first().map(Priority::as_str))
            .opt("parent_id", filter.children_of)
            .opt("status", filter.step_names.first())
            .non_empty("tags", &filter.tags)
            .opt("search", filter.search.as_ref())
            .opt("workflow_id", filter.workflow_id)
            .opt("step_id", filter.step_id)
            .flag("root_only", filter.root_only)
            .flag("includeArchived", filter.include_archived)
            .into_value()
    }

    async fn fetch_task_list(&self, filter: &TaskFilter) -> ServiceResult<Vec<Task>> {
        let variables = self.filter_to_variables(filter);

        Ok(self
            .execute_with_fragments(
                tasks::LIST_TASKS,
                &[tasks::TASK_LIST_FIELDS],
                variables,
                "tasks",
            )
            .await?)
    }

    pub async fn create_task(&self, options: CreateTaskOptions) -> ServiceResult<TaskId> {
        in_memory!(self, create_task(options));

        if options.title.trim().is_empty() {
            return Err(ServiceError::validation_failed("Title cannot be empty"));
        }

        let variables = Vars::new()
            .set("project_id", &self.project_id)
            .set("title", &options.title)
            .opt("description", options.description.as_ref())
            .opt("level", options.level.as_ref().map(Level::as_str))
            .opt("priority", options.priority.as_ref().map(Priority::as_str))
            .non_empty("tags", &options.tags)
            .opt("parent_id", options.parent_id)
            .opt("workflow_id", options.workflow_id)
            .opt("worktree", options.worktree.as_ref())
            .into_value();

        let task_id: TaskId = self
            .execute_id(tasks::CREATE_TASK, variables, "create_task")
            .await?;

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
        in_memory!(self, get_task(id));
        let mut task = self.fetch_task(id).await?;
        hydrate_task(&mut task, None, None, None);
        Ok(task)
    }

    pub async fn get_task_summary(&self, id: TaskId) -> ServiceResult<Task> {
        in_memory!(self, get_task(id));
        let task = self.fetch_task_summary(id).await?;
        Ok(self.fetch_lookups().await.hydrate(task))
    }

    pub async fn get_task_title(&self, id: TaskId) -> ServiceResult<String> {
        in_memory!(self, get_task_title(id));

        let response: TaskTitle = self
            .execute(tasks::GET_TASK_TITLE, json!({ "id": id }), "task")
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

        let variables = json!({
            "project_id": self.project_id,
            "task_id": id,
            "parent_id": task.parent_id.unwrap_or(id),
            "include_parent": include_parent,
            "workflow_id": task.workflow_id.unwrap_or_else(WorkflowId::nil),
            "include_workflow": include_workflow,
        });

        let related: ShowTaskRelated = self
            .execute_compound_with_fragments(
                tasks::SHOW_TASK_RELATED,
                &[
                    tasks::TASK_SUMMARY_FIELDS,
                    wf_queries::WORKFLOW_FIELDS,
                    TASK_RUN_FIELDS,
                ],
                variables,
            )
            .await?;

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

        self.execute_id(
            tasks::RESOLVE_SHORT_ID,
            json!({ "project_id": self.project_id, "prefix": prefix }),
            "resolveShortId",
        )
        .await
        .map_err(|_| ServiceError::task_not_found(prefix))
    }

    pub async fn update_task(&self, id: TaskId, options: UpdateTaskOptions) -> ServiceResult<()> {
        in_memory!(self, update_task(id, options));

        let mut vars = Vars::new()
            .set("id", id)
            .opt("title", options.title.as_ref())
            .opt("description", options.description)
            .opt("level", options.level.as_ref())
            .opt("archived", options.archived)
            .opt("parent_id", options.parent_id)
            .opt("worktree", options.worktree);

        if let Some(ref priority_opt) = options.priority {
            vars = vars.set("priority", priority_opt.as_ref().map(Priority::as_str));
        }

        if !options.add_tags.is_empty() || !options.remove_tags.is_empty() {
            let mut tags = self.fetch_task(id).await?.tags;

            for tag in &options.add_tags {
                if !tags.contains(tag) {
                    tags.push(tag.clone());
                }
            }

            tags.retain(|t| !options.remove_tags.contains(t));
            vars = vars.set("tags", tags);
        }

        self.execute_void(tasks::UPDATE_TASK, vars.into_value())
            .await?;

        Ok(())
    }

    pub async fn set_current_step(&self, task_id: TaskId, step_id: StepId) -> ServiceResult<()> {
        in_memory!(self, set_current_step(task_id, step_id));
        self.void_op(
            tasks::MOVE_TO_STEP,
            json!({ "task_id": task_id, "step_id": step_id }),
        )
        .await
    }

    pub async fn advance_to_step(&self, task_id: TaskId, step_id: StepId) -> ServiceResult<()> {
        in_memory!(self, set_current_step(task_id, step_id));
        self.void_op(
            tasks::ADVANCE_TO_STEP,
            json!({ "task_id": task_id, "step_id": step_id }),
        )
        .await
    }

    pub async fn delete_task(&self, id: TaskId, cascade: bool) -> ServiceResult<()> {
        in_memory!(self, delete_task(id, cascade));
        self.void_op(tasks::DELETE_TASK, json!({ "id": id, "cascade": cascade }))
            .await
    }

    pub async fn task_exists(&self, id: TaskId) -> ServiceResult<bool> {
        in_memory!(self, task_exists(id));

        match self.fetch_task(id).await {
            Ok(_) => Ok(true),
            Err(ServiceError::TaskNotFound { .. }) => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub async fn list_tasks(&self, filter: &TaskFilter) -> ServiceResult<Vec<Task>> {
        in_memory!(self, list_tasks(filter));
        let tasks = self.fetch_task_list(filter).await?;
        Ok(self.fetch_lookups().await.hydrate_all(tasks))
    }

    pub async fn list_tasks_without_lookups(
        &self,
        filter: &TaskFilter,
    ) -> ServiceResult<Vec<Task>> {
        in_memory!(self, list_tasks(filter));
        self.list_tasks_with_lookups(filter, None, None, None).await
    }

    pub async fn list_tasks_with_lookups(
        &self,
        filter: &TaskFilter,
        workflow_names: Option<&HashMap<WorkflowId, String>>,
        step_names: Option<&HashMap<StepId, String>>,
        step_types: Option<&HashMap<StepId, StepType>>,
    ) -> ServiceResult<Vec<Task>> {
        in_memory!(self, list_tasks(filter));

        let mut tasks = self.fetch_task_list(filter).await?;

        for task in &mut tasks {
            hydrate_task(task, workflow_names, step_names, step_types);
        }

        Ok(tasks)
    }

    pub async fn list_ready(&self) -> ServiceResult<Vec<Task>> {
        in_memory!(self, list_ready());

        let tasks: Vec<Task> = self
            .execute_with_fragments(
                tasks::READY_TASKS,
                &[tasks::READY_TASK_FIELDS],
                json!({ "project_id": self.project_id }),
                "list_ready",
            )
            .await?;

        Ok(self.fetch_lookups().await.hydrate_all(tasks))
    }

    pub async fn set_parent(&self, child_id: TaskId, parent_id: TaskId) -> ServiceResult<()> {
        in_memory!(self, set_parent(child_id, parent_id));
        self.void_op(
            tasks::UPDATE_TASK,
            json!({ "id": child_id, "parent_id": parent_id }),
        )
        .await
    }

    pub async fn remove_parent(&self, child_id: TaskId) -> ServiceResult<()> {
        in_memory!(self, remove_parent(child_id));
        self.void_op(
            tasks::UPDATE_TASK,
            json!({ "id": child_id, "parent_id": Value::Null }),
        )
        .await
    }

    pub async fn add_dependency(
        &self,
        task_id: TaskId,
        depends_on_id: TaskId,
    ) -> ServiceResult<()> {
        in_memory!(self, add_dependency(task_id, depends_on_id));
        self.void_op(
            tasks::CREATE_DEPENDENCY,
            json!({ "task_id": task_id, "depends_on_id": depends_on_id }),
        )
        .await
    }

    pub async fn remove_dependency(
        &self,
        task_id: TaskId,
        depends_on_id: TaskId,
    ) -> ServiceResult<()> {
        in_memory!(self, remove_dependency(task_id, depends_on_id));
        self.void_op(
            tasks::DELETE_DEPENDENCY,
            json!({ "task_id": task_id, "depends_on_id": depends_on_id }),
        )
        .await
    }

    pub async fn sync_dependencies(
        &self,
        task_id: TaskId,
        depends_on_ids: &[TaskId],
    ) -> ServiceResult<()> {
        in_memory!(self, sync_dependencies(task_id, depends_on_ids));
        self.void_op(
            tasks::SYNC_TASK_DEPENDENCIES,
            json!({ "task_id": task_id, "depends_on_ids": depends_on_ids }),
        )
        .await
    }

    pub async fn get_blockers(&self, id: TaskId) -> ServiceResult<Vec<BlockerNode>> {
        in_memory!(self, get_blockers(id));

        let task = self.fetch_task(id).await?;

        Ok(task
            .blockers
            .iter()
            .map(|b| BlockerNode {
                id: b.id,
                title: b.title.clone(),
                level: "task".to_string(),
                step_name: None,
                children: vec![],
            })
            .collect())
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

        let path: Vec<TaskId> = self
            .execute(
                tasks::FIND_PATH,
                json!({ "from_id": from_id, "to_id": to_id }),
                "find_path",
            )
            .await?;

        Ok((!path.is_empty()).then_some(path))
    }

    pub async fn get_parent(&self, task_id: TaskId) -> ServiceResult<Option<TaskId>> {
        in_memory!(self, get_parent(task_id));
        Ok(self.fetch_task(task_id).await?.parent_id)
    }

    pub async fn get_children(&self, task_id: TaskId) -> ServiceResult<Vec<TaskId>> {
        in_memory!(self, get_children(task_id));
        Ok(self
            .fetch_task(task_id)
            .await?
            .children
            .into_iter()
            .map(|c| c.id)
            .collect())
    }

    pub async fn get_dependencies(&self, task_id: TaskId) -> ServiceResult<Vec<TaskId>> {
        in_memory!(self, get_dependencies(task_id));
        Ok(self
            .fetch_task(task_id)
            .await?
            .blockers
            .into_iter()
            .map(|b| b.id)
            .collect())
    }

    pub async fn get_dependents(&self, task_id: TaskId) -> ServiceResult<Vec<TaskId>> {
        in_memory!(self, get_dependents(task_id));
        Ok(self
            .fetch_task(task_id)
            .await?
            .dependents
            .into_iter()
            .map(|d| d.id)
            .collect())
    }

    pub async fn add_section(&self, id: TaskId, section: Section) -> ServiceResult<Section> {
        in_memory!(self, add_section(id, section));

        Ok(self
            .execute(
                tasks::CREATE_SECTION,
                section_variables(id, &section),
                "create_section",
            )
            .await?)
    }

    pub async fn upsert_section(&self, id: TaskId, section: Section) -> ServiceResult<Section> {
        in_memory!(self, upsert_section(id, section));

        Ok(self
            .execute(
                tasks::UPSERT_SECTION,
                section_variables(id, &section),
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
        let matching: Vec<&SectionRow> = rows
            .sections
            .iter()
            .filter(|s| s.section_type == section_type.as_str())
            .collect();

        let to_delete: Vec<&str> = match indices {
            Some(indices) => indices
                .into_iter()
                .filter_map(|idx| matching.get(idx).map(|s| s.id.as_str()))
                .collect(),
            None => matching.iter().map(|s| s.id.as_str()).collect(),
        };

        for section_id in to_delete {
            self.execute_void(tasks::DELETE_SECTION, json!({ "id": section_id }))
                .await?;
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
            .ok_or_else(|| section_not_found(&section_type, ordinal))?;

        Ok(self
            .execute(
                tasks::UPDATE_SECTION,
                json!({ "id": section.id, "content": new_content }),
                "update_section",
            )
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
            .ok_or_else(|| section_not_found(&section_type, ordinal))?;
        let removed = task
            .sections
            .get(index)
            .cloned()
            .ok_or_else(|| section_not_found(&section_type, ordinal))?;

        self.void_op(tasks::DELETE_SECTION, json!({ "id": section.id }))
            .await?;

        Ok(removed)
    }

    async fn find_checklist_row(
        &self,
        id: TaskId,
        section_order: u32,
    ) -> ServiceResult<SectionRow> {
        let (_, rows) = self.fetch_task_with_row_ids(id).await?;

        rows.sections
            .into_iter()
            .find(|s| s.is(&SectionType::ChecklistItem, section_order))
            .ok_or_else(|| {
                ServiceError::validation_failed(format!(
                    "Checklist item section with section_order {section_order} not found"
                ))
            })
    }

    pub async fn mark_checklist_item_done(
        &self,
        id: TaskId,
        section_order: u32,
    ) -> ServiceResult<Section> {
        in_memory!(self, mark_checklist_item_done(id, section_order));

        let section = self.find_checklist_row(id, section_order).await?;
        let variables = json!({
            "id": section.id,
            "done": true,
            "done_at": chrono::Utc::now().to_rfc3339(),
        });

        Ok(self
            .execute(tasks::UPDATE_SECTION, variables, "update_section")
            .await?)
    }

    pub async fn toggle_checklist_item_done(
        &self,
        id: TaskId,
        section_order: u32,
    ) -> ServiceResult<Section> {
        in_memory!(self, toggle_checklist_item_done(id, section_order));

        let section = self.find_checklist_row(id, section_order).await?;
        let new_done = !section.done.unwrap_or(false);
        let done_at = if new_done {
            json!(chrono::Utc::now().to_rfc3339())
        } else {
            Value::Null
        };

        let variables = json!({
            "id": section.id,
            "done": new_done,
            "done_at": done_at,
        });

        Ok(self
            .execute(tasks::UPDATE_SECTION, variables, "update_section")
            .await?)
    }

    pub async fn add_code_ref(&self, id: TaskId, code_ref: CodeRef) -> ServiceResult<()> {
        in_memory!(self, add_code_ref(id, code_ref));
        self.void_op(
            tasks::CREATE_CODE_REF,
            code_ref_variables("task_id", id, &code_ref),
        )
        .await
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
                        self.execute_void(tasks::DELETE_CODE_REF, json!({ "id": code_ref.id }))
                            .await?;
                    }
                }
            }
            None => {
                self.execute_void(tasks::DELETE_TASK_CODE_REFS, json!({ "task_id": id }))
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

        let _updated: Vec<CodeRef> = self
            .execute(
                tasks::SET_CODE_REFS,
                json!({ "task_id": id, "refs": refs }),
                "set_code_refs",
            )
            .await?;

        Ok(())
    }

    pub async fn append_ref(&self, id: TaskId, code_ref: &CodeRef) -> ServiceResult<()> {
        in_memory!(self, add_code_ref(id, code_ref.clone()));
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
            ServiceError::validation_failed(format!("Section at index {section_index} not found"))
        })?;

        self.execute_void(
            tasks::CREATE_CODE_REF,
            code_ref_variables("section_id", &section.id, code_ref),
        )
        .await?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_harness::{MockGql, dummy_client, task_json, workflow_json};
    use proptest::prelude::*;
    use vertebrae_core::{Id, fixture_id as fid};

    fn workflow_with_steps(
        id: &str,
        steps: Vec<(&str, &str, Option<&str>, i32)>,
    ) -> WorkflowWithStepSummaries {
        let mut wf = workflow_json(id, "Workflow");
        wf["workflow_steps"] = json!(
            steps
                .into_iter()
                .map(|(sid, name, st, order)| json!({
                    "id": fid(sid),
                    "name": name,
                    "step_type": st,
                    "step_order": order,
                }))
                .collect::<Vec<_>>()
        );
        serde_json::from_value(wf).unwrap()
    }

    proptest! {
        #[test]
        fn workflow_index_hydration_is_order_independent(reverse in any::<bool>()) {
            let target = workflow_with_steps("wf-1", vec![
                ("s-2", "Done", Some("finish"), 2),
                ("s-0", "Backlog", Some("llm_inference"), 0),
                ("s-1", "Review", Some("route"), 1),
            ]);
            let other = workflow_with_steps("wf-other", vec![]);
            let workflows = if reverse { vec![other, target.clone()] } else { vec![target.clone(), other] };

            let index = WorkflowIndex::new(workflows);
            let mut raw = task_json("t-1", "Task");
            raw["workflow_id"] = json!(fid("wf-1"));
            raw["current_step_id"] = json!(fid("s-1"));
            let task: Task = serde_json::from_value(raw).unwrap();
            let hydrated = index.hydrate(task);

            prop_assert_eq!(hydrated.workflow_name.as_deref(), Some("Workflow"));
            prop_assert_eq!(hydrated.step_name.as_deref(), Some("Review"));
            prop_assert_eq!(hydrated.step_type, Some(StepType::Route));

            let progress = target.task_progress(Some(Id::fixture("s-1"))).unwrap();
            prop_assert_eq!(progress.current_step_index, 1);
            prop_assert_eq!(progress.prev_step_name.as_deref(), Some("Backlog"));
            prop_assert_eq!(progress.next_step_name.as_deref(), Some("Done"));
        }
    }

    #[test]
    fn filter_to_variables_omits_unset_fields_and_sets_present_fields() {
        let client = dummy_client();
        let empty = client.filter_to_variables(&TaskFilter::default());
        assert_eq!(empty, json!({ "project_id": fid("test-project") }));

        let filter = TaskFilter {
            levels: vec![Level::Ticket],
            priorities: vec![Priority::High],
            children_of: Some(Id::fixture("p-1")),
            step_names: vec!["todo".into()],
            tags: vec!["bug".into()],
            search: Some("auth".into()),
            workflow_id: Some(Id::fixture("wf-1")),
            step_id: Some(Id::fixture("s-1")),
            root_only: true,
            include_archived: true,
            ..Default::default()
        };
        let vars = client.filter_to_variables(&filter);
        assert_eq!(vars["level"], json!("ticket"));
        assert_eq!(vars["priority"], json!("high"));
        assert_eq!(vars["status"], json!("todo"));
        assert_eq!(vars["root_only"], json!(true));
        assert_eq!(vars["includeArchived"], json!(true));
    }

    #[tokio::test]
    async fn task_crud_titles_show_bundle_and_tag_updates() {
        let gql = MockGql::start().await;
        let t1: TaskId = Id::fixture("t-1");
        let dep: TaskId = Id::fixture("t-dep");

        assert!(
            gql.client()
                .create_task(CreateTaskOptions::new("   "))
                .await
                .is_err()
        );

        let mut raw = task_json("t-1", "Ship feature");
        raw["tags"] = json!(["a", "b"]);
        gql.mock_ok_table(&[
            ("CreateTask", "create_task", json!({ "id": fid("t-1") })),
            (
                "SyncTaskDependencies",
                "sync_task_dependencies",
                json!({ "id": fid("t-1") }),
            ),
            ("GetTask(", "task", raw),
            ("ListWorkflows", "workflows", json!([])),
            ("UpdateTask", "update_task", json!({ "id": fid("t-1") })),
        ])
        .await;

        let mut opts = CreateTaskOptions::new("Ship feature");
        opts.depends_on = vec![dep];
        assert_eq!(gql.client().create_task(opts).await.unwrap(), t1);

        let upd = UpdateTaskOptions {
            add_tags: vec!["b".into(), "c".into()],
            remove_tags: vec!["a".into()],
            priority: Some(None),
            ..Default::default()
        };
        gql.client().update_task(t1, upd).await.unwrap();

        let reqs = gql.requests().await;
        let upd_req = reqs
            .iter()
            .find(|r| r["variables"].get("tags").is_some())
            .unwrap();
        assert_eq!(upd_req["variables"]["tags"], json!(["b", "c"]));
        assert_eq!(upd_req["variables"]["priority"], Value::Null);
    }

    #[tokio::test]
    async fn task_titles_and_show_bundle_round_trips() {
        let gql = MockGql::start().await;
        let t1: TaskId = Id::fixture("t-1");

        gql.mock_ok("GetTask(", "task", task_json("t-1", "Ship feature"))
            .await;
        gql.mock_raw(
            "TaskTitles",
            json!({ "data": { "task0": { "id": fid("t-1"), "title": "Ship feature" } } }),
        )
        .await;
        gql.mock_raw(
            "ShowTaskRelated",
            json!({ "data": { "parent": null, "workflow": null, "task_runs": [], "workflows": [] } }),
        )
        .await;

        assert_eq!(
            gql.client().get_task_titles(&[t1]).await.unwrap(),
            vec![(t1, "Ship feature".to_string())]
        );
        assert!(gql.client().get_task_titles(&[]).await.unwrap().is_empty());
        assert_eq!(
            gql.client()
                .get_task_show_bundle(t1)
                .await
                .unwrap()
                .unwrap()
                .task
                .title,
            "Ship feature"
        );
    }

    #[tokio::test]
    async fn sections_checklist_and_code_refs_contracts() {
        let gql = MockGql::start().await;
        let t1: TaskId = Id::fixture("t-1");

        let mut raw = task_json("t-1", "Task");
        raw["sections"] = json!([
            { "id": "sec-0", "section_type": "checklist_item", "content": "item 1", "section_order": 0, "done": true },
            { "id": "sec-1", "section_type": "goal", "content": "goal 1", "section_order": 0, "done": false },
        ]);
        raw["code_refs"] =
            json!([{ "id": "ref-0", "path": "src/lib.rs", "line_start": 1, "line_end": 2 }]);
        gql.mock_ok("GetTask(", "task", raw).await;
        gql.mock_ok(
            "UpdateSection",
            "update_section",
            json!({ "section_type": "checklist_item", "content": "item 1", "section_order": 0, "done": false }),
        )
        .await;
        gql.mock_ok("DeleteSection", "delete_section", json!({ "id": "sec-1" }))
            .await;
        gql.mock_ok("CreateCodeRef", "create_code_ref", json!({ "id": "ref-1" }))
            .await;
        gql.mock_ok("DeleteCodeRef", "delete_code_ref", json!({ "id": "ref-0" }))
            .await;

        let toggled = gql
            .client()
            .toggle_checklist_item_done(t1, 0)
            .await
            .unwrap();
        assert_eq!(toggled.done, Some(false));

        let removed = gql
            .client()
            .remove_section_by_ordinal(t1, SectionType::Goal, 0)
            .await
            .unwrap();
        assert_eq!(removed.content, "goal 1");

        let code_ref = CodeRef {
            path: "src/main.rs".into(),
            line_start: Some(10),
            line_end: Some(20),
            name: None,
            description: None,
        };
        gql.client()
            .append_section_ref(t1, 0, &code_ref)
            .await
            .unwrap();
        gql.client()
            .remove_code_refs(t1, Some(vec![0]))
            .await
            .unwrap();

        let reqs = gql.requests().await;
        let toggle_req = reqs
            .iter()
            .find(|r| r["variables"].get("done").is_some())
            .unwrap();
        assert_eq!(toggle_req["variables"]["done"], json!(false));
        assert_eq!(toggle_req["variables"]["done_at"], Value::Null);
    }
}
