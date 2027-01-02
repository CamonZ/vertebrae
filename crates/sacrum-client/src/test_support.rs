use crate::{GraphqlClient, SacrumConfig, TaskCheckout};
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use vertebrae_core::StepAddress;
use vertebrae_core::error::{ServiceError, ServiceResult};
use vertebrae_core::execution_service::{
    StopRunTarget, TaskRunHistoryEntry, TaskRunHistoryPage, TaskRunHistoryQuery,
    TaskRunHistoryTask, TaskSubtreeExecutionSummary, TaskSubtreeRunTarget,
};
use vertebrae_core::models::*;
use vertebrae_core::notification_service::{
    Notification, NotificationPage, NotificationPageQuery, NotificationSeverity,
    validate_notification_message,
};
use vertebrae_core::service::*;
use vertebrae_core::workflow_service::*;
use vertebrae_core::{
    ArtifactId, NotificationId, SessionLogId, StepExecutionId, StepId, StepKind, TaskId, TaskRunId,
    WorkflowId,
};

#[derive(Default)]
struct MockState {
    tasks: HashMap<TaskId, Task>,
    /// child_id -> parent_id
    parents: HashMap<TaskId, TaskId>,
    /// task_id -> set of blocker_ids
    dependencies: HashMap<TaskId, HashSet<TaskId>>,
    workflows: HashMap<WorkflowId, Workflow>,
    /// executions stored by id
    executions: HashMap<StepExecutionId, StepExecution>,
    /// task runs stored by id
    task_runs: HashMap<TaskRunId, TaskRun>,
    /// logs stored by id
    logs: HashMap<SessionLogId, SessionLog>,
    /// steps stored by id
    steps: HashMap<StepId, Step>,
    /// artifacts stored by id
    artifacts: HashMap<ArtifactId, Artifact>,
    artifact_subjects: HashMap<ArtifactId, (String, String)>,
    /// next server-assigned section order by task and section type
    next_section_orders: HashMap<(TaskId, SectionType), u32>,
    next_id: u64,
}

impl MockState {
    fn gen_id<K>(&mut self) -> vertebrae_core::Id<K> {
        self.next_id += 1;
        uuid::Uuid::from_u128(MOCK_ID_BASE | u128::from(self.next_id)).into()
    }
}

type State = Arc<Mutex<MockState>>;

pub const MOCK_ID_PREFIX: &str = "6d6f636b-";
const MOCK_ID_BASE: u128 = 0x6d6f_636b_u128 << 96;

pub fn id<K>(text: &str) -> vertebrae_core::Id<K> {
    text.parse().expect("command IDs are full UUIDs")
}

impl Memory {
    pub(crate) async fn create_task(&self, options: CreateTaskOptions) -> ServiceResult<TaskId> {
        let mut s = self.state.lock().unwrap();
        let id = options.id.unwrap_or_else(|| s.gen_id());
        let task = Task {
            id,
            title: options.title.clone(),
            description: options.description.clone(),
            level: options.level.clone().unwrap_or(Level::Task),
            priority: options.priority.clone(),
            tags: options.tags.clone(),
            created_at: Some(Utc::now()),
            updated_at: Some(Utc::now()),
            started_at: None,
            completed_at: None,
            sections: vec![],
            code_refs: vec![],
            blockers: vec![],
            dependents: vec![],
            children: vec![],
            archived: false,
            worktree: options.worktree.clone(),
            rejection_reason: None,
            project_id: None,
            number: None,
            key: None,
            workflow_id: options.workflow_id,
            current_step_id: None,
            workflow_name: None,
            step_name: None,
            step_type: None,
            run_controls: None,
            parent_id: options.parent_id,
            dependency_ids: options.depends_on.clone(),
        };
        s.tasks.insert(id, task);

        if let Some(parent_id) = &options.parent_id {
            if !s.tasks.contains_key(parent_id) {
                s.tasks.remove(&id);
                return Err(ServiceError::task_not_found(parent_id));
            }
            s.parents.insert(id, *parent_id);
        }

        for dep_id in &options.depends_on {
            if !s.tasks.contains_key(dep_id) {
                s.tasks.remove(&id);
                return Err(ServiceError::task_not_found(dep_id));
            }
            s.dependencies.entry(id).or_default().insert(*dep_id);
        }

        Ok(id)
    }

    pub(crate) async fn get_task(&self, id: TaskId) -> ServiceResult<Task> {
        let s = self.state.lock().unwrap();
        let mut task = s
            .tasks
            .get(&id)
            .cloned()
            .ok_or_else(|| ServiceError::task_not_found(id))?;

        // Populate children from parent relationships
        task.children = s
            .parents
            .iter()
            .filter(|(_, p)| **p == id)
            .filter_map(|(c, _)| s.tasks.get(c).cloned())
            .collect();

        // Populate blockers from dependencies
        if let Some(blocker_ids) = s.dependencies.get(&id) {
            task.blockers = blocker_ids
                .iter()
                .filter_map(|bid| s.tasks.get(bid).cloned())
                .collect();
        }

        // Populate dependents (tasks that depend on this one)
        task.dependents = s
            .dependencies
            .iter()
            .filter(|(_, blockers)| blockers.contains(&id))
            .filter_map(|(tid, _)| s.tasks.get(tid).cloned())
            .collect();

        Ok(task)
    }

    pub(crate) async fn resolve_task_id(&self, prefix: &str) -> ServiceResult<TaskId> {
        let s = self.state.lock().unwrap();
        let matches: Vec<&TaskId> = s
            .tasks
            .keys()
            .filter(|id| id.to_string().starts_with(prefix))
            .collect();
        match matches.len() {
            0 => Err(ServiceError::task_not_found(prefix)),
            1 => Ok(*matches[0]),
            _ => Err(ServiceError::validation_failed(format!(
                "Prefix '{}' matches multiple tasks",
                prefix
            ))),
        }
    }

    pub(crate) async fn resolve_key(&self, key: &str) -> ServiceResult<TaskId> {
        let parsed: vertebrae_core::TaskKey = key.parse()?;
        let s = self.state.lock().unwrap();
        s.tasks
            .values()
            .find(|task| task.key.as_ref() == Some(&parsed))
            .map(|task| task.id)
            .ok_or_else(|| ServiceError::task_not_found(key))
    }

    pub(crate) async fn update_task(
        &self,
        id: TaskId,
        options: UpdateTaskOptions,
    ) -> ServiceResult<()> {
        let mut s = self.state.lock().unwrap();
        let task = s
            .tasks
            .get_mut(&id)
            .ok_or_else(|| ServiceError::task_not_found(id))?;
        if let Some(title) = &options.title {
            task.title = title.clone();
        }
        if let Some(desc) = &options.description {
            task.description = desc.clone();
        }
        if let Some(pri) = &options.priority {
            task.priority = pri.clone();
        }
        if let Some(archived) = options.archived {
            task.archived = archived;
        }
        if let Some(worktree) = &options.worktree {
            task.worktree = worktree.clone();
        }
        for tag in &options.add_tags {
            if !task.tags.contains(tag) {
                task.tags.push(tag.clone());
            }
        }
        task.tags.retain(|tag| !options.remove_tags.contains(tag));
        task.updated_at = Some(Utc::now());
        Ok(())
    }

    pub(crate) async fn set_current_step(
        &self,
        task_id: TaskId,
        step_id: StepId,
    ) -> ServiceResult<()> {
        let mut s = self.state.lock().unwrap();
        let task = s
            .tasks
            .get_mut(&task_id)
            .ok_or_else(|| ServiceError::task_not_found(task_id))?;
        task.current_step_id = Some(step_id);
        Ok(())
    }

    pub(crate) async fn advance_to_step(
        &self,
        task_id: TaskId,
        step_id: StepId,
    ) -> ServiceResult<()> {
        self.set_current_step(task_id, step_id).await
    }

    pub(crate) async fn delete_task(&self, id: TaskId, cascade: bool) -> ServiceResult<()> {
        let mut s = self.state.lock().unwrap();
        if !s.tasks.contains_key(&id) {
            return Err(ServiceError::task_not_found(id));
        }
        if cascade {
            let children: Vec<TaskId> = s
                .parents
                .iter()
                .filter(|(_, p)| **p == id)
                .map(|(c, _)| *c)
                .collect();
            for child_id in children {
                s.tasks.remove(&child_id);
                s.parents.remove(&child_id);
                s.dependencies.remove(&child_id);
            }
        }
        s.tasks.remove(&id);
        s.parents.remove(&id);
        s.dependencies.remove(&id);
        // Remove from other tasks' dependency sets
        for deps in s.dependencies.values_mut() {
            deps.remove(&id);
        }
        Ok(())
    }

    pub(crate) async fn task_exists(&self, id: TaskId) -> ServiceResult<bool> {
        let s = self.state.lock().unwrap();
        Ok(s.tasks.contains_key(&id))
    }

    pub(crate) async fn list_tasks(&self, filter: &TaskFilter) -> ServiceResult<Vec<Task>> {
        let s = self.state.lock().unwrap();
        let tasks: Vec<Task> = s
            .tasks
            .values()
            .filter(|task| filter.levels.is_empty() || filter.levels.contains(&task.level))
            .filter(|task| filter.workflow_id.is_none() || task.workflow_id == filter.workflow_id)
            .filter(|task| filter.step_id.is_none() || task.current_step_id == filter.step_id)
            .cloned()
            .collect();
        Ok(tasks)
    }

    pub(crate) async fn list_task_checkouts(&self) -> ServiceResult<Vec<TaskCheckout>> {
        let s = self.state.lock().unwrap();
        Ok(s.tasks
            .values()
            .map(|task| TaskCheckout {
                id: task.id,
                key: task.key.clone(),
                level: task.level.clone(),
                archived: task.archived,
                worktree: task.worktree.clone(),
            })
            .collect())
    }

    pub(crate) async fn list_ready(&self) -> ServiceResult<Vec<Task>> {
        let all = self.list_tasks(&TaskFilter::default()).await?;
        let s = self.state.lock().unwrap();
        Ok(all
            .into_iter()
            .filter(|t| {
                s.dependencies
                    .get(&t.id)
                    .map(|d| d.is_empty())
                    .unwrap_or(true)
            })
            .collect())
    }

    pub(crate) async fn set_parent(
        &self,
        child_id: TaskId,
        parent_id: TaskId,
    ) -> ServiceResult<()> {
        let mut s = self.state.lock().unwrap();
        if !s.tasks.contains_key(&child_id) {
            return Err(ServiceError::task_not_found(child_id));
        }
        if !s.tasks.contains_key(&parent_id) {
            return Err(ServiceError::task_not_found(parent_id));
        }
        s.parents.insert(child_id, parent_id);
        // Also update the task's parent_id field
        if let Some(task) = s.tasks.get_mut(&child_id) {
            task.parent_id = Some(parent_id);
        }
        Ok(())
    }

    pub(crate) async fn remove_parent(&self, child_id: TaskId) -> ServiceResult<()> {
        let mut s = self.state.lock().unwrap();
        s.parents.remove(&child_id);
        // Also clear the task's parent_id field
        if let Some(task) = s.tasks.get_mut(&child_id) {
            task.parent_id = None;
        }
        Ok(())
    }

    pub(crate) async fn add_dependency(
        &self,
        task_id: TaskId,
        depends_on_id: TaskId,
    ) -> ServiceResult<()> {
        let mut s = self.state.lock().unwrap();
        if !s.tasks.contains_key(&task_id) {
            return Err(ServiceError::task_not_found(task_id));
        }
        if !s.tasks.contains_key(&depends_on_id) {
            return Err(ServiceError::task_not_found(depends_on_id));
        }
        s.dependencies
            .entry(task_id)
            .or_default()
            .insert(depends_on_id);
        // Also update the task's dependency_ids field
        if let Some(task) = s.tasks.get_mut(&task_id)
            && !task.dependency_ids.contains(&depends_on_id)
        {
            task.dependency_ids.push(depends_on_id);
        }
        Ok(())
    }

    pub(crate) async fn remove_dependency(
        &self,
        task_id: TaskId,
        depends_on_id: TaskId,
    ) -> ServiceResult<()> {
        let mut s = self.state.lock().unwrap();
        if let Some(deps) = s.dependencies.get_mut(&task_id) {
            deps.remove(&depends_on_id);
        }
        // Also update the task's dependency_ids field
        if let Some(task) = s.tasks.get_mut(&task_id) {
            task.dependency_ids.retain(|id| *id != depends_on_id);
        }
        Ok(())
    }

    pub(crate) async fn get_blockers(&self, id: TaskId) -> ServiceResult<Vec<BlockerNode>> {
        let s = self.state.lock().unwrap();
        if !s.tasks.contains_key(&id) {
            return Err(ServiceError::task_not_found(id));
        }
        let blockers = s
            .dependencies
            .get(&id)
            .map(|deps| {
                deps.iter()
                    .filter_map(|dep_id| {
                        s.tasks.get(dep_id).map(|t| BlockerNode {
                            id: *dep_id,
                            title: t.title.clone(),
                            level: t.level.as_str().to_string(),
                            step_name: None,
                            children: vec![],
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(blockers)
    }

    pub(crate) async fn get_incomplete_blockers_with_details(
        &self,
        id: TaskId,
    ) -> ServiceResult<Vec<Task>> {
        let blockers = self.get_blockers(id).await?;
        let s = self.state.lock().unwrap();
        Ok(blockers
            .iter()
            .filter_map(|b| s.tasks.get(&b.id).cloned())
            .collect())
    }

    pub(crate) async fn find_path(
        &self,
        from_id: TaskId,
        to_id: TaskId,
    ) -> ServiceResult<Option<Vec<TaskId>>> {
        let s = self.state.lock().unwrap();
        if !s.tasks.contains_key(&from_id) {
            return Err(ServiceError::task_not_found(from_id));
        }
        if !s.tasks.contains_key(&to_id) {
            return Err(ServiceError::task_not_found(to_id));
        }
        if from_id == to_id {
            return Ok(Some(vec![from_id]));
        }
        // Simple BFS
        let mut visited = HashSet::new();
        let mut queue = std::collections::VecDeque::new();
        let mut parent_map: HashMap<TaskId, TaskId> = HashMap::new();
        queue.push_back(from_id);
        visited.insert(from_id);
        while let Some(current) = queue.pop_front() {
            if let Some(deps) = s.dependencies.get(&current) {
                for dep in deps {
                    if !visited.contains(dep) {
                        visited.insert(*dep);
                        parent_map.insert(*dep, current);
                        if *dep == to_id {
                            // Reconstruct path
                            let mut path = vec![to_id];
                            let mut cur = to_id;
                            while let Some(prev) = parent_map.get(&cur) {
                                path.push(*prev);
                                cur = *prev;
                            }
                            path.reverse();
                            return Ok(Some(path));
                        }
                        queue.push_back(*dep);
                    }
                }
            }
        }
        Ok(None)
    }

    pub(crate) async fn get_parent(&self, task_id: TaskId) -> ServiceResult<Option<TaskId>> {
        let s = self.state.lock().unwrap();
        Ok(s.parents.get(&task_id).cloned())
    }

    pub(crate) async fn get_children(&self, task_id: TaskId) -> ServiceResult<Vec<TaskId>> {
        let s = self.state.lock().unwrap();
        Ok(s.parents
            .iter()
            .filter(|(_, p)| **p == task_id)
            .map(|(c, _)| *c)
            .collect())
    }

    pub(crate) async fn get_dependencies(&self, task_id: TaskId) -> ServiceResult<Vec<TaskId>> {
        let s = self.state.lock().unwrap();
        Ok(s.dependencies
            .get(&task_id)
            .map(|d| d.iter().cloned().collect())
            .unwrap_or_default())
    }

    pub(crate) async fn get_dependents(&self, task_id: TaskId) -> ServiceResult<Vec<TaskId>> {
        let s = self.state.lock().unwrap();
        Ok(s.dependencies
            .iter()
            .filter(|(_, blockers)| blockers.contains(&task_id))
            .map(|(tid, _)| *tid)
            .collect())
    }

    pub(crate) async fn add_section(
        &self,
        id: TaskId,
        mut section: Section,
    ) -> ServiceResult<Section> {
        let mut s = self.state.lock().unwrap();
        if !s.tasks.contains_key(&id) {
            return Err(ServiceError::task_not_found(id));
        }

        let key = (id, section.section_type.clone());
        let assigned_order = match section.order {
            Some(order) => {
                let next_order = s.next_section_orders.entry(key).or_insert(0);
                *next_order = (*next_order).max(order + 1);
                Some(order)
            }
            None => {
                let next_order = s.next_section_orders.entry(key).or_insert(0);
                let order = *next_order;
                *next_order += 1;
                Some(order)
            }
        };
        section.order = assigned_order;

        let task = s
            .tasks
            .get_mut(&id)
            .ok_or_else(|| ServiceError::task_not_found(id))?;
        task.sections.push(section.clone());
        Ok(section)
    }

    pub(crate) async fn remove_sections(
        &self,
        id: TaskId,
        section_type: SectionType,
        _indices: Option<Vec<usize>>,
    ) -> ServiceResult<()> {
        let mut s = self.state.lock().unwrap();
        let task = s
            .tasks
            .get_mut(&id)
            .ok_or_else(|| ServiceError::task_not_found(id))?;
        task.sections.retain(|s| s.section_type != section_type);
        Ok(())
    }

    pub(crate) async fn edit_section_by_ordinal(
        &self,
        id: TaskId,
        section_type: SectionType,
        ordinal: u32,
        new_content: &str,
    ) -> ServiceResult<Section> {
        let mut s = self.state.lock().unwrap();
        let task = s
            .tasks
            .get_mut(&id)
            .ok_or_else(|| ServiceError::task_not_found(id))?;
        for sec in &mut task.sections {
            if sec.section_type == section_type && sec.order == Some(ordinal) {
                sec.content = new_content.to_string();
                return Ok(sec.clone());
            }
        }
        Err(ServiceError::validation_failed("Section not found"))
    }

    pub(crate) async fn remove_section_by_ordinal(
        &self,
        id: TaskId,
        section_type: SectionType,
        ordinal: u32,
    ) -> ServiceResult<Section> {
        let mut s = self.state.lock().unwrap();
        let task = s
            .tasks
            .get_mut(&id)
            .ok_or_else(|| ServiceError::task_not_found(id))?;
        let Some(index) = task
            .sections
            .iter()
            .position(|s| s.section_type == section_type && s.order == Some(ordinal))
        else {
            return Err(ServiceError::validation_failed("Section not found"));
        };
        Ok(task.sections.remove(index))
    }

    pub(crate) async fn mark_checklist_item_done(
        &self,
        id: TaskId,
        section_order: u32,
    ) -> ServiceResult<Section> {
        let mut s = self.state.lock().unwrap();
        let task = s
            .tasks
            .get_mut(&id)
            .ok_or_else(|| ServiceError::task_not_found(id))?;
        for sec in &mut task.sections {
            if sec.section_type == SectionType::ChecklistItem && sec.order == Some(section_order) {
                sec.mark_done();
                return Ok(sec.clone());
            }
        }
        Err(ServiceError::validation_failed("Checklist item not found"))
    }

    pub(crate) async fn toggle_section_done(
        &self,
        id: TaskId,
        section_type: SectionType,
        ordinal: u32,
    ) -> ServiceResult<Section> {
        let mut s = self.state.lock().unwrap();
        let task = s
            .tasks
            .get_mut(&id)
            .ok_or_else(|| ServiceError::task_not_found(id))?;
        let section = task
            .sections
            .iter_mut()
            .find(|sec| sec.section_type == section_type && sec.order == Some(ordinal))
            .ok_or_else(|| ServiceError::validation_failed("Section not found"))?;

        if section.done.unwrap_or(false) {
            section.done = Some(false);
            section.done_at = None;
        } else {
            section.mark_done();
        }
        Ok(section.clone())
    }

    pub(crate) async fn swap_section_orders(
        &self,
        id: TaskId,
        section_type: SectionType,
        first: u32,
        second: u32,
    ) -> ServiceResult<()> {
        let mut s = self.state.lock().unwrap();
        let task = s
            .tasks
            .get_mut(&id)
            .ok_or_else(|| ServiceError::task_not_found(id))?;
        let position = |ordinal: u32| {
            task.sections
                .iter()
                .position(|sec| sec.section_type == section_type && sec.order == Some(ordinal))
                .ok_or_else(|| ServiceError::validation_failed("Section not found"))
        };
        let first_index = position(first)?;
        let second_index = position(second)?;

        task.sections[first_index].order = Some(second);
        task.sections[second_index].order = Some(first);
        Ok(())
    }

    pub(crate) async fn add_code_ref(&self, id: TaskId, code_ref: CodeRef) -> ServiceResult<()> {
        let mut s = self.state.lock().unwrap();
        let task = s
            .tasks
            .get_mut(&id)
            .ok_or_else(|| ServiceError::task_not_found(id))?;
        task.code_refs.push(code_ref);
        Ok(())
    }

    pub(crate) async fn remove_code_refs(
        &self,
        id: TaskId,
        indices: Option<Vec<usize>>,
    ) -> ServiceResult<()> {
        let mut s = self.state.lock().unwrap();
        let task = s
            .tasks
            .get_mut(&id)
            .ok_or_else(|| ServiceError::task_not_found(id))?;

        if let Some(indices) = indices {
            // Remove refs at specific indices (in reverse order to preserve indices)
            let mut sorted_indices = indices;
            sorted_indices.sort_by(|a, b| b.cmp(a));
            for idx in sorted_indices {
                if idx < task.code_refs.len() {
                    task.code_refs.remove(idx);
                }
            }
        } else {
            // If no indices specified, remove all refs
            task.code_refs.clear();
        }
        Ok(())
    }

    pub(crate) async fn append_ref(&self, id: TaskId, code_ref: &CodeRef) -> ServiceResult<()> {
        self.add_code_ref(id, code_ref.clone()).await
    }

    pub(crate) async fn append_section_ref(
        &self,
        id: TaskId,
        section_index: usize,
        code_ref: &CodeRef,
    ) -> ServiceResult<()> {
        let mut s = self.state.lock().unwrap();
        let task = s
            .tasks
            .get_mut(&id)
            .ok_or_else(|| ServiceError::task_not_found(id))?;
        if section_index < task.sections.len() {
            task.sections[section_index].refs.push(code_ref.clone());
        }
        Ok(())
    }
}

impl Memory {
    pub(crate) async fn create_workflow(
        &self,
        options: CreateWorkflowOptions,
    ) -> ServiceResult<WorkflowId> {
        let mut s = self.state.lock().unwrap();
        let id = s.gen_id();
        let wf = Workflow {
            id: Some(id),
            name: options.name.clone(),
            description: options.description.clone(),
            initial_step: None,
            metadata: std::collections::HashMap::new(),
            order: options.order,
            is_default: options.is_default,
            kanban_column: options.kanban_column.clone(),
            factory_name: options.factory_name.clone(),
            transitions: Vec::new(),
            created_at: Some(Utc::now()),
            updated_at: Some(Utc::now()),
        };
        s.workflows.insert(id, wf);
        Ok(id)
    }

    pub(crate) async fn get_workflow(&self, id: WorkflowId) -> ServiceResult<Workflow> {
        let s = self.state.lock().unwrap();
        s.workflows
            .get(&id)
            .cloned()
            .ok_or_else(|| ServiceError::validation_failed(format!("Workflow not found: {}", id)))
    }

    pub(crate) async fn resolve_workflow_id(&self, prefix: &str) -> ServiceResult<WorkflowId> {
        let s = self.state.lock().unwrap();
        let prefix_lower = prefix.to_lowercase();
        let matches: Vec<WorkflowId> = s
            .workflows
            .keys()
            .filter(|id| id.to_string().starts_with(&prefix_lower))
            .copied()
            .collect();
        match matches.len() {
            0 => Err(ServiceError::validation_failed(format!(
                "workflow with prefix '{}' not found",
                prefix
            ))),
            1 => Ok(matches.into_iter().next().unwrap()),
            _ => Err(ServiceError::validation_failed(format!(
                "ambiguous prefix '{}': multiple workflows match: {}",
                prefix,
                matches
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
        }
    }

    pub(crate) async fn list_workflows(&self) -> ServiceResult<Vec<WorkflowSummary>> {
        let s = self.state.lock().unwrap();
        Ok(s.workflows
            .iter()
            .map(|(id, w)| {
                let wf_id = w.id.unwrap_or(*id);
                let step_count = s
                    .steps
                    .values()
                    .filter(|st| st.workflow_id == wf_id)
                    .count();
                WorkflowSummary {
                    id: wf_id,
                    name: w.name.clone(),
                    description: w.description.clone(),
                    step_count,
                    is_default: w.is_default,
                }
            })
            .collect())
    }

    pub(crate) async fn list_workflows_full(&self) -> ServiceResult<Vec<Workflow>> {
        let s = self.state.lock().unwrap();
        Ok(s.workflows.values().cloned().collect())
    }

    pub(crate) async fn update_workflow(
        &self,
        id: WorkflowId,
        options: UpdateWorkflowOptions,
    ) -> ServiceResult<()> {
        let mut s = self.state.lock().unwrap();
        let wf = s.workflows.get_mut(&id).ok_or_else(|| {
            ServiceError::validation_failed(format!("Workflow not found: {}", id))
        })?;
        if let Some(name) = &options.name {
            wf.name = name.clone();
        }
        if let Some(description) = &options.description {
            wf.description = description.clone();
        }
        if let Some(is_default) = options.is_default {
            wf.is_default = is_default;
        }
        if let Some(kanban_column) = &options.kanban_column {
            wf.kanban_column = kanban_column.clone();
        }
        if let Some(factory_name) = &options.factory_name {
            wf.factory_name = factory_name.clone();
        }
        Ok(())
    }

    pub(crate) async fn delete_workflow(&self, id: WorkflowId) -> ServiceResult<()> {
        let mut s = self.state.lock().unwrap();
        s.workflows.remove(&id);
        Ok(())
    }

    pub(crate) async fn assign_workflow(
        &self,
        task_id: TaskId,
        workflow_id: WorkflowId,
    ) -> ServiceResult<AssignResult> {
        let mut s = self.state.lock().unwrap();
        let step_id = s.gen_id();
        let task = s
            .tasks
            .get_mut(&task_id)
            .ok_or_else(|| ServiceError::task_not_found(task_id))?;
        task.workflow_id = Some(workflow_id);
        task.current_step_id = Some(step_id);
        Ok(AssignResult {
            task_id: task_id,
            workflow_id: workflow_id,
            first_step_name: "step1".to_string(),
        })
    }

    pub(crate) async fn unassign_workflow(&self, task_id: TaskId) -> ServiceResult<()> {
        let mut s = self.state.lock().unwrap();
        let task = s
            .tasks
            .get_mut(&task_id)
            .ok_or_else(|| ServiceError::task_not_found(task_id))?;
        task.workflow_id = None;
        task.current_step_id = None;
        Ok(())
    }

    pub(crate) async fn get_workflow_info(
        &self,
        workflow_id: WorkflowId,
        _current_step_id: Option<StepId>,
    ) -> ServiceResult<WorkflowInfo> {
        let s = self.state.lock().unwrap();
        let wf = s.workflows.get(&workflow_id);
        Ok(WorkflowInfo {
            id: workflow_id,
            name: wf.map(|w| w.name.clone()).unwrap_or_default(),
            current_step_id: None,
            current_step_name: "step1".to_string(),
            current_step_index: 0,
            total_steps: 1,
            prev_step_name: None,
            next_step_name: None,
        })
    }

    pub(crate) async fn create_workflow_transition(
        &self,
        _from_workflow_id: WorkflowId,
        _to_workflow_id: WorkflowId,
        _label: &str,
        _target_step_id: Option<StepId>,
    ) -> ServiceResult<WorkflowTransition> {
        Ok(WorkflowTransition {
            id: Some(vertebrae_core::Id::fixture("mock-transition")),
            from_workflow: vertebrae_core::Id::fixture("a"),
            to_workflow: vertebrae_core::Id::fixture("b"),
            label: "test".to_string(),
            target_step: None,
            created_at: Some(Utc::now()),
        })
    }

    pub(crate) async fn list_workflow_transitions(
        &self,
        _from_workflow_id: Option<WorkflowId>,
    ) -> ServiceResult<Vec<WorkflowTransition>> {
        Ok(vec![])
    }

    pub(crate) async fn list_workflow_transitions_with_names(
        &self,
        from_workflow_id: Option<WorkflowId>,
    ) -> ServiceResult<(
        Vec<WorkflowTransition>,
        std::collections::HashMap<WorkflowId, String>,
    )> {
        let transitions = self.list_workflow_transitions(from_workflow_id).await?;
        let workflow_names = self
            .list_workflows()
            .await?
            .into_iter()
            .map(|workflow| (workflow.id, workflow.name))
            .collect();
        Ok((transitions, workflow_names))
    }

    pub(crate) async fn delete_workflow_transition(
        &self,
        _from_workflow_id: WorkflowId,
        _to_workflow_id: WorkflowId,
    ) -> ServiceResult<()> {
        Ok(())
    }
}

fn task_run_controls(active_run: Option<TaskRun>, has_workflow: bool) -> TaskRunControls {
    match active_run {
        Some(run) => TaskRunControls {
            runnable: false,
            stoppable: run.is_stoppable(),
            disabled_reason_code: Some(
                if run.is_stoppable() {
                    "active_run"
                } else {
                    "stopping"
                }
                .to_string(),
            ),
            disabled_reason: Some("Task already has an active run".to_string()),
            active_run: Some(run),
        },
        None => TaskRunControls {
            runnable: has_workflow,
            stoppable: false,
            disabled_reason_code: (!has_workflow).then(|| "missing_workflow".to_string()),
            disabled_reason: (!has_workflow).then(|| "Task has no workflow assigned".to_string()),
            active_run: None,
        },
    }
}

fn active_run_for_task(s: &MockState, task_id: TaskId) -> Option<TaskRun> {
    s.task_runs
        .values()
        .filter(|run| run.task_id == task_id && run.is_active())
        .max_by(|a, b| a.inserted_at.cmp(&b.inserted_at))
        .cloned()
}

fn sync_task_run_controls(s: &mut MockState, task_id: TaskId) {
    let active_run = active_run_for_task(s, task_id);
    if let Some(task) = s.tasks.get_mut(&task_id) {
        task.run_controls = Some(task_run_controls(active_run, task.workflow_id.is_some()));
    }
}

impl Memory {
    pub(crate) async fn get_execution(
        &self,
        id: StepExecutionId,
    ) -> ServiceResult<Option<StepExecution>> {
        let s = self.state.lock().unwrap();
        Ok(s.executions.get(&id).cloned())
    }

    pub(crate) async fn list_executions_for_task(
        &self,
        task_id: TaskId,
    ) -> ServiceResult<Vec<StepExecution>> {
        let s = self.state.lock().unwrap();
        let mut executions: Vec<StepExecution> = s
            .executions
            .values()
            .filter(|e| e.task_id == task_id)
            .cloned()
            .collect();
        executions.sort_by_key(|e| e.started_at);
        Ok(executions)
    }

    pub(crate) async fn add_log(&self, mut log: SessionLog) -> ServiceResult<SessionLogId> {
        let mut s = self.state.lock().unwrap();
        let id = s.gen_id();
        log.id = Some(id);
        s.logs.insert(id, log);
        Ok(id)
    }

    pub(crate) async fn list_logs_for_execution(
        &self,
        execution_id: StepExecutionId,
    ) -> ServiceResult<Vec<SessionLog>> {
        let s = self.state.lock().unwrap();
        let mut logs: Vec<SessionLog> = s
            .logs
            .values()
            .filter(|l| l.step_execution_id == execution_id)
            .cloned()
            .collect();
        logs.sort_by_key(|log| (log.created_at, log.id));
        Ok(logs)
    }

    pub(crate) async fn update_execution_status(
        &self,
        execution_id: StepExecutionId,
        params: vertebrae_core::execution_service::UpdateExecutionStatusParams,
    ) -> ServiceResult<()> {
        let mut s = self.state.lock().unwrap();
        let execution = s.executions.get_mut(&execution_id).ok_or_else(|| {
            ServiceError::validation_failed(format!("execution not found: {}", execution_id))
        })?;
        execution.status = params.status;
        if let Some(out) = params.output {
            execution.output = Some(out);
        }
        if let Some(model) = params.model {
            execution.model_used = Some(model);
        }
        if let Some(provider) = params.model_provider {
            execution.model_provider = Some(provider);
        }
        Ok(())
    }

    /// The in-memory execution model has no conversation id to store.
    pub(crate) async fn record_native_session_id(
        &self,
        execution_id: StepExecutionId,
    ) -> ServiceResult<()> {
        if self
            .state
            .lock()
            .unwrap()
            .executions
            .contains_key(&execution_id)
        {
            Ok(())
        } else {
            Err(ServiceError::validation_failed(format!(
                "execution not found: {execution_id}"
            )))
        }
    }

    pub(crate) async fn orchestrate_task(&self, task_id: TaskId) -> ServiceResult<()> {
        let s = self.state.lock().unwrap();
        let task = s.tasks.values().find(|t| t.id == task_id).ok_or_else(|| {
            ServiceError::validation_failed(format!("task not found: {}", task_id))
        })?;
        if task.workflow_id.is_none() {
            return Err(ServiceError::validation_failed(format!(
                "Task {} has no workflow assigned",
                task_id
            )));
        }
        Ok(())
    }

    pub(crate) async fn stop_orchestrator(&self, _task_id: TaskId) -> ServiceResult<()> {
        Ok(())
    }

    pub(crate) async fn active_run(&self, task_id: TaskId) -> ServiceResult<Option<TaskRun>> {
        let s = self.state.lock().unwrap();
        Ok(active_run_for_task(&s, task_id))
    }

    pub(crate) async fn task_runs(&self, task_id: TaskId) -> ServiceResult<Vec<TaskRun>> {
        let s = self.state.lock().unwrap();
        let mut runs: Vec<TaskRun> = s
            .task_runs
            .values()
            .filter(|run| run.task_id == task_id)
            .cloned()
            .collect();
        runs.sort_by_key(|run| run.inserted_at);
        Ok(runs)
    }

    pub(crate) async fn task_subtree_execution_summary(
        &self,
        task_id: TaskId,
    ) -> ServiceResult<TaskSubtreeExecutionSummary> {
        let s = self.state.lock().unwrap();
        if !s.tasks.contains_key(&task_id) {
            return Err(ServiceError::task_not_found(task_id.to_string()));
        }

        let mut subtree = HashSet::from([task_id]);
        let mut frontier = vec![task_id];

        while let Some(parent_id) = frontier.pop() {
            for (&child_id, &child_parent_id) in &s.parents {
                if child_parent_id == parent_id && subtree.insert(child_id) {
                    frontier.push(child_id);
                }
            }
        }

        let mut matching_runs: Vec<&TaskRun> = s
            .task_runs
            .values()
            .filter(|run| subtree.contains(&run.task_id))
            .collect();

        matching_runs.sort_by(|a, b| (b.updated_at, &b.id).cmp(&(a.updated_at, &a.id)));

        let total_runs = matching_runs.len() as u64;
        let total_executions = s
            .executions
            .values()
            .filter(|execution| subtree.contains(&execution.task_id))
            .count() as u64;

        let latest_run = matching_runs.first().map(|run| TaskSubtreeRunTarget {
            task_id: run.task_id,
            task_run_id: run.id,
        });

        Ok(TaskSubtreeExecutionSummary {
            total_runs,
            total_executions,
            latest_run,
        })
    }

    pub(crate) async fn task_run_history(
        &self,
        query: TaskRunHistoryQuery,
    ) -> ServiceResult<TaskRunHistoryPage> {
        let s = self.state.lock().unwrap();
        let search = query
            .search
            .as_deref()
            .map(|search| search.trim().to_lowercase())
            .unwrap_or_default();
        let finished = |run: &TaskRun| {
            matches!(
                run.status,
                TaskRunStatus::Completed | TaskRunStatus::Stopped
            )
        };
        let mut matching: Vec<(&TaskRun, &Task)> = s
            .task_runs
            .values()
            .filter_map(|run| s.tasks.get(&run.task_id).map(|task| (run, task)))
            // Sacrum joins each run's task to its workflow.
            .filter(|(_, task)| task.workflow_id.is_some() && !task.archived)
            .filter(|(run, task)| {
                search.is_empty()
                    || run.id.to_string().starts_with(&search)
                    || task.id.to_string().starts_with(&search)
                    || task.title.to_lowercase().contains(&search)
            })
            .collect();
        let hidden_completed_count = if query.include_completed {
            0
        } else {
            matching
                .iter()
                .filter(|(run, task)| task.completed_at.is_none() && finished(run))
                .count() as u64
        };
        if !query.include_completed {
            matching.retain(|(run, task)| task.completed_at.is_none() && !finished(run));
        }
        matching.sort_by(|(a, _), (b, _)| (b.updated_at, &b.id).cmp(&(a.updated_at, &a.id)));
        if let Some(cursor) = &query.after {
            matching.retain(|(run, _)| {
                (run.updated_at, &run.id) < (Some(cursor.updated_at), &cursor.id)
            });
        }
        let limit = query.limit.unwrap_or(50);
        let has_more = matching.len() > limit;
        let entries = matching
            .into_iter()
            .take(limit)
            .map(|(run, task)| TaskRunHistoryEntry {
                task_run: run.clone(),
                task: TaskRunHistoryTask {
                    id: task.id,
                    title: task.title.clone(),
                    level: task.level.clone(),
                    parent_id: task.parent_id,
                    workflow_id: task.workflow_id,
                    workflow_name: task.workflow_name.clone(),
                    completed_at: task.completed_at,
                },
            })
            .collect();
        Ok(TaskRunHistoryPage {
            entries,
            has_more,
            hidden_completed_count,
        })
    }

    pub(crate) async fn task_run(&self, task_run_id: TaskRunId) -> ServiceResult<Option<TaskRun>> {
        let s = self.state.lock().unwrap();
        Ok(s.task_runs.get(&task_run_id).cloned())
    }

    pub(crate) async fn task_run_trace(
        &self,
        root_task_run_id: TaskRunId,
    ) -> ServiceResult<TaskRunTrace> {
        let s = self.state.lock().unwrap();
        match s.task_runs.get(&root_task_run_id) {
            Some(run)
                if run.parent_task_run_id.is_none()
                    && run.root_task_run_id.is_none_or(|id| id == root_task_run_id) => {}
            Some(_) => {
                return Err(ServiceError::validation_failed(format!(
                    "task run trace must be requested by root TaskRun ID: {}",
                    root_task_run_id
                )));
            }
            None => {
                return Err(ServiceError::validation_failed(format!(
                    "task run not found: {}",
                    root_task_run_id
                )));
            }
        }
        let runs: Vec<TaskRun> = s
            .task_runs
            .values()
            .filter(|run| {
                run.id == root_task_run_id || run.root_task_run_id == Some(root_task_run_id)
            })
            .cloned()
            .collect();
        if runs.is_empty() {
            return Err(ServiceError::validation_failed(format!(
                "task run not found: {}",
                root_task_run_id
            )));
        }
        let run_ids: HashSet<TaskRunId> = runs.iter().map(|run| run.id).collect();
        let step_executions: Vec<StepExecution> = s
            .executions
            .values()
            .filter(|execution| {
                execution
                    .task_run_id
                    .is_some_and(|id| run_ids.contains(&id))
            })
            .cloned()
            .collect();
        let session_logs = {
            let execution_ids: HashSet<StepExecutionId> = step_executions
                .iter()
                .filter_map(|execution| execution.id)
                .collect();
            s.logs
                .values()
                .filter(|log| execution_ids.contains(&log.step_execution_id))
                .cloned()
                .collect()
        };

        Ok(TaskRunTrace {
            root_task_run_id,
            task_runs: runs,
            step_executions,
            session_logs,
        })
    }

    pub(crate) async fn run_workflow(
        &self,
        task_id: TaskId,
        max_concurrency: Option<i32>,
    ) -> ServiceResult<TaskRun> {
        let mut s = self.state.lock().unwrap();
        let Some(workflow_id) = s
            .tasks
            .get(&task_id)
            .ok_or_else(|| ServiceError::task_not_found(task_id))?
            .workflow_id
        else {
            return Err(ServiceError::validation_failed(format!(
                "Task {} has no assigned workflow",
                task_id
            )));
        };

        let run_id = s.gen_id();
        let execution_id = s.gen_id();
        let now = Utc::now();
        let mut execution = StepExecution::new(task_id, workflow_id, "mock_step")
            .with_task_run_id(run_id)
            .with_config(vertebrae_core::StepConfig::LlmInference(Box::new(
                vertebrae_core::LlmInferenceConfig {
                    prompt: Some("mock prompt".to_string()),
                    ..Default::default()
                },
            )))
            .with_output("mock output")
            .with_context(r#"{"mock":"context"}"#)
            .with_transition_result("mock_next_step")
            .with_model_used("claude-opus-4")
            .with_model_provider("anthropic")
            .with_session_id("mock-session-id")
            .with_token_usage(vertebrae_core::TokenUsage::new(123, 45))
            .with_cost_usd(0.001)
            .with_duration_ms(250)
            .with_handoff(r#"{"to":"mock_next_step"}"#);
        execution.id = Some(execution_id);
        s.executions.insert(execution_id, execution);

        let run = TaskRun {
            id: run_id,
            task_id,
            project_id: vertebrae_core::Id::fixture("mock-project"),
            user_id: None,
            status: TaskRunStatus::Executing,
            max_concurrency,
            started_at: Some(now),
            ended_at: None,
            stop_requested_at: None,
            latest_step_execution_id: Some(execution_id),
            outcome_kind: None,
            outcome_context: None,
            parent_task_run_id: None,
            root_task_run_id: None,
            triggered_by_step_execution_id: None,
            actual_location_id: None,
            actual_daemon_id: None,
            admission_diagnosis: None,
            inserted_at: Some(now),
            updated_at: Some(now),
        };
        s.task_runs.insert(run_id, run.clone());
        sync_task_run_controls(&mut s, task_id);
        Ok(run)
    }

    pub(crate) async fn stop_run(&self, target: StopRunTarget) -> ServiceResult<Option<TaskRun>> {
        let mut s = self.state.lock().unwrap();
        let run_id = match target {
            StopRunTarget::TaskRunId(task_run_id) => Some(task_run_id),
            StopRunTarget::TaskId(task_id) => active_run_for_task(&s, task_id).map(|run| run.id),
        };

        let Some(run_id) = run_id else {
            return Ok(None);
        };

        let now = Utc::now();
        let stopped = {
            let run = s.task_runs.get_mut(&run_id).ok_or_else(|| {
                ServiceError::validation_failed(format!("task run not found: {}", run_id))
            })?;
            run.status = TaskRunStatus::Stopping;
            run.stop_requested_at = Some(now);
            run.updated_at = Some(now);
            run.clone()
        };
        sync_task_run_controls(&mut s, stopped.task_id);
        Ok(Some(stopped))
    }

    pub(crate) async fn human_input_draft(
        &self,
        _execution_id: StepExecutionId,
    ) -> ServiceResult<vertebrae_core::HumanInputDraft> {
        Err(ServiceError::validation_failed(
            "human_input drafts are not supported by the mock backend",
        ))
    }

    pub(crate) async fn set_human_input_draft(
        &self,
        _execution_id: StepExecutionId,
        _values: serde_json::Map<String, serde_json::Value>,
    ) -> ServiceResult<vertebrae_core::HumanInputDraft> {
        Err(ServiceError::validation_failed(
            "human_input drafts are not supported by the mock backend",
        ))
    }

    pub(crate) async fn submit_human_input_draft(
        &self,
        _execution_id: StepExecutionId,
    ) -> ServiceResult<vertebrae_core::HumanInputDraft> {
        Err(ServiceError::validation_failed(
            "human_input drafts are not supported by the mock backend",
        ))
    }
}

impl Memory {
    pub(crate) async fn create_step(&self, step: &Step) -> ServiceResult<Step> {
        self.steps.created.lock().unwrap().push(step.clone());
        vertebrae_core::validate_step_config(step)?;
        let mut s = self.state.lock().unwrap();
        let id = step.id.unwrap_or_else(|| s.gen_id());
        let mut stored = step.clone();
        stored.id = Some(id);
        s.steps.insert(id, stored.clone());
        Ok(stored)
    }

    pub(crate) async fn create_step_with_id(&self, id: StepId, step: &Step) -> ServiceResult<Step> {
        self.steps.created.lock().unwrap().push(step.clone());
        vertebrae_core::validate_step_config(step)?;
        let mut s = self.state.lock().unwrap();
        let mut stored = step.clone();
        stored.id = Some(id);
        s.steps.insert(id, stored.clone());
        Ok(stored)
    }

    pub(crate) async fn get_step(&self, id: StepId) -> ServiceResult<Option<Step>> {
        let s = self.state.lock().unwrap();
        Ok(s.steps.get(&id).cloned())
    }

    pub(crate) async fn resolve_step_id(
        &self,
        prefix: &str,
        workflow_id: Option<WorkflowId>,
    ) -> ServiceResult<StepId> {
        let s = self.state.lock().unwrap();
        let prefix_lower = prefix.to_lowercase();
        let matches: Vec<StepId> = s
            .steps
            .iter()
            .filter(|(_, step)| match workflow_id {
                Some(wf) => step.workflow_id == wf,
                None => true,
            })
            .filter(|(id, _)| id.to_string().starts_with(&prefix_lower))
            .map(|(id, _)| *id)
            .collect();
        match matches.len() {
            0 => Err(ServiceError::validation_failed(format!(
                "step with prefix '{}' not found",
                prefix
            ))),
            1 => Ok(matches.into_iter().next().unwrap()),
            _ => Err(ServiceError::validation_failed(format!(
                "ambiguous prefix '{}': multiple steps match: {}",
                prefix,
                matches
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
        }
    }

    pub(crate) async fn list_steps_for_workflow(
        &self,
        workflow_id: WorkflowId,
    ) -> ServiceResult<Vec<Step>> {
        let s = self.state.lock().unwrap();
        Ok(s.steps
            .values()
            .filter(|step| step.workflow_id == workflow_id)
            .cloned()
            .collect())
    }

    pub(crate) async fn update_step(
        &self,
        id: StepId,
        updates: &StepUpdate,
    ) -> ServiceResult<WorkflowId> {
        self.steps.updated.lock().unwrap().push(updates.clone());
        let existing = self
            .get_step(id)
            .await?
            .ok_or_else(|| ServiceError::validation_failed(format!("Step not found: {id}")))?;
        let mut updated = existing;
        if let Some(patch) = &updates.config {
            vertebrae_core::apply_config_patch(&mut updated, patch)?;
        }

        let mut s = self.state.lock().unwrap();
        let step = s
            .steps
            .get_mut(&id)
            .ok_or_else(|| ServiceError::validation_failed(format!("Step not found: {}", id)))?;
        if let Some(name) = &updates.name {
            step.name = name.clone();
        }
        if let Some(goal) = &updates.goal {
            step.goal = Some(goal.clone());
        }
        if let Some(harness) = updates.harness {
            step.harness = Some(harness);
        }
        step.kind = updated.kind;
        if let Some(order) = updates.order {
            step.order = order;
        }
        if let Some(transitions) = &updates.transitions_to {
            step.transitions_to = transitions.clone();
        }
        if let Some(persistence_update) = &updates.persistence_options {
            step.persistence_options = persistence_update.clone();
        }
        Ok(step.workflow_id)
    }

    pub(crate) async fn delete_step(&self, id: StepId) -> ServiceResult<()> {
        let mut s = self.state.lock().unwrap();
        s.steps.remove(&id);
        Ok(())
    }

    pub(crate) async fn list_all_steps(&self) -> ServiceResult<Vec<Step>> {
        let s = self.state.lock().unwrap();
        Ok(s.steps.values().cloned().collect())
    }
}

impl Memory {
    pub(crate) async fn create_artifact(
        &self,
        input: CreateArtifactInput,
    ) -> ServiceResult<Artifact> {
        input.validate().map_err(ServiceError::validation_failed)?;

        let mut state = self.state.lock().unwrap();
        let subject = input
            .subject_type
            .clone()
            .zip(input.subject_id.clone())
            .unwrap_or_else(|| ("project".to_string(), "mock-project".to_string()));
        if let Some(logical_name) = input.logical_name.as_deref()
            && state.artifacts.iter().any(|(id, artifact)| {
                artifact.logical_name.as_deref() == Some(logical_name)
                    && state.artifact_subjects.get(id) == Some(&subject)
            })
        {
            return Err(ServiceError::validation_failed(format!(
                "artifact logical name '{logical_name}' already exists for this subject"
            )));
        }
        let id = state.gen_id();
        let now = Utc::now();
        let artifact = Artifact {
            id,
            project_id: Some(vertebrae_core::Id::fixture("mock-project")),
            filename: input.filename,
            body: input.body,
            logical_name: input.logical_name,
            metadata: input.metadata,
            created_at: Some(now),
            updated_at: Some(now),
        };
        state.artifact_subjects.insert(id, subject);
        state.artifacts.insert(id, artifact.clone());
        Ok(artifact)
    }

    pub(crate) async fn list_artifacts(&self) -> ServiceResult<Vec<Artifact>> {
        let state = self.state.lock().unwrap();
        let mut artifacts: Vec<_> = state.artifacts.values().cloned().collect();
        artifacts.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(artifacts)
    }

    pub(crate) async fn list_task_artifacts(
        &self,
        task_id: TaskId,
    ) -> ServiceResult<Vec<Artifact>> {
        let state = self.state.lock().unwrap();
        let subject = ("task".to_string(), task_id.to_string());
        let mut artifacts: Vec<_> = state
            .artifacts
            .iter()
            .filter(|(id, _)| state.artifact_subjects.get(*id) == Some(&subject))
            .map(|(_, artifact)| artifact.clone())
            .collect();
        artifacts.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(artifacts)
    }

    pub(crate) async fn get_artifact(&self, id: ArtifactId) -> ServiceResult<Artifact> {
        self.state
            .lock()
            .unwrap()
            .artifacts
            .get(&id)
            .cloned()
            .ok_or_else(|| ServiceError::artifact_not_found(id))
    }

    pub(crate) async fn get_artifact_by_logical_name(
        &self,
        input: GetArtifactByLogicalNameInput,
    ) -> ServiceResult<Artifact> {
        input.validate().map_err(ServiceError::validation_failed)?;
        let state = self.state.lock().unwrap();
        state
            .artifacts
            .iter()
            .find(|(id, artifact)| {
                artifact.logical_name.as_deref() == Some(&input.logical_name)
                    && state.artifact_subjects.get(*id)
                        == Some(&(input.subject_type.clone(), input.subject_id.clone()))
            })
            .map(|(_, artifact)| artifact.clone())
            .ok_or_else(|| ServiceError::artifact_not_found(&input.logical_name))
    }

    pub(crate) async fn update_artifact(
        &self,
        id: ArtifactId,
        input: UpdateArtifactInput,
    ) -> ServiceResult<Artifact> {
        input.validate().map_err(ServiceError::validation_failed)?;
        if !input.has_updates() {
            return Err(ServiceError::validation_failed(
                "At least one artifact field must be updated",
            ));
        }

        let mut state = self.state.lock().unwrap();
        let artifact = state
            .artifacts
            .get(&id)
            .ok_or_else(|| ServiceError::artifact_not_found(id))?;
        let subject = input
            .subject_type
            .clone()
            .zip(input.subject_id.clone())
            .or_else(|| state.artifact_subjects.get(&id).cloned());
        let logical_name = input
            .logical_name
            .as_ref()
            .or(artifact.logical_name.as_ref());
        if let (Some(subject), Some(logical_name)) = (subject.as_ref(), logical_name)
            && state.artifacts.iter().any(|(other_id, artifact)| {
                *other_id != id
                    && artifact.logical_name.as_deref() == Some(logical_name)
                    && state.artifact_subjects.get(other_id) == Some(subject)
            })
        {
            return Err(ServiceError::validation_failed(format!(
                "artifact logical name '{logical_name}' already exists for this subject"
            )));
        }
        let artifact = state
            .artifacts
            .get_mut(&id)
            .ok_or_else(|| ServiceError::artifact_not_found(id))?;
        if let Some(filename) = input.filename {
            artifact.filename = filename;
        }
        if let Some(body) = input.body {
            artifact.body = body;
        }
        if let Some(logical_name) = input.logical_name {
            artifact.logical_name = Some(logical_name);
        }
        if let Some(metadata) = input.metadata {
            artifact.metadata = Some(metadata);
        }
        artifact.updated_at = Some(Utc::now());
        let updated = artifact.clone();
        if let Some(subject) = input.subject_type.zip(input.subject_id) {
            state.artifact_subjects.insert(id, subject);
        }
        Ok(updated)
    }

    pub(crate) async fn delete_artifact(&self, id: ArtifactId) -> ServiceResult<Artifact> {
        self.state
            .lock()
            .unwrap()
            .artifacts
            .remove(&id)
            .ok_or_else(|| ServiceError::artifact_not_found(id))
    }
}

pub fn mock_services() -> GraphqlClient {
    mock_services_with_seeder().0
}

pub struct MockSeeder {
    state: State,
}

impl MockSeeder {
    /// Insert a workflow with a specific ID into the mock state.
    pub fn insert_workflow(&self, id: &str, name: &str) {
        let id: WorkflowId = vertebrae_core::Id::fixture(id);
        let mut s = self.state.lock().unwrap();
        s.workflows.insert(
            id,
            Workflow {
                id: Some(id),
                name: name.to_string(),
                description: None,
                initial_step: None,
                metadata: std::collections::HashMap::new(),
                order: 0,
                is_default: false,
                kanban_column: None,
                factory_name: None,
                transitions: Vec::new(),
                created_at: Some(Utc::now()),
                updated_at: Some(Utc::now()),
            },
        );
    }

    /// Assign a readable key (and its number) to a seeded task in the mock state.
    pub fn set_task_key(&self, task_id: TaskId, key: &str) {
        let parsed: vertebrae_core::TaskKey = key.parse().expect("valid task key");
        let mut s = self.state.lock().unwrap();
        let task = s
            .tasks
            .get_mut(&task_id)
            .expect("task must exist before assigning a key");
        task.number = Some(parsed.number());
        task.key = Some(parsed);
    }
}

impl Memory {
    pub(crate) async fn publish_notification(
        &self,
        message: &str,
        severity: NotificationSeverity,
    ) -> ServiceResult<Notification> {
        validate_notification_message(message)?;
        let mut notifications = self.notifications.lock().unwrap();
        // Microsecond timestamps, strictly increasing, like Sacrum's history order.
        let now = chrono::SubsecRound::trunc_subsecs(Utc::now(), 6);
        let inserted_at = notifications.last().map_or(now, |last| {
            now.max(last.inserted_at + chrono::Duration::microseconds(1))
        });
        let notification = Notification {
            id: self.state.lock().unwrap().gen_id(),
            project_id: vertebrae_core::Id::fixture("mock-project"),
            message: message.into(),
            severity,
            inserted_at,
            read_at: None,
        };
        notifications.push(notification.clone());
        Ok(notification)
    }

    pub(crate) async fn list_notifications(
        &self,
        query: NotificationPageQuery,
    ) -> ServiceResult<NotificationPage> {
        let limit = query.limit.unwrap_or(50);
        let mut matching: Vec<Notification> = self
            .notifications
            .lock()
            .unwrap()
            .iter()
            .filter(|notification| !query.unread_only || notification.read_at.is_none())
            .filter(|notification| {
                query.after.as_ref().is_none_or(|cursor| {
                    (notification.inserted_at, notification.id) > (cursor.inserted_at, cursor.id)
                })
            })
            .cloned()
            .collect();
        matching.sort_by(|a, b| (a.inserted_at, &a.id).cmp(&(b.inserted_at, &b.id)));
        let has_more = matching.len() > limit;
        matching.truncate(limit);
        Ok(NotificationPage {
            notifications: matching,
            has_more,
        })
    }

    pub(crate) async fn mark_notifications_read(
        &self,
        ids: &[NotificationId],
    ) -> ServiceResult<Vec<Notification>> {
        let now = Utc::now();
        Ok(self
            .notifications
            .lock()
            .unwrap()
            .iter_mut()
            .filter(|notification| ids.contains(&notification.id))
            .map(|notification| {
                notification.read_at.get_or_insert(now);
                notification.clone()
            })
            .collect())
    }
}

#[derive(Default)]
pub(crate) struct Memory {
    state: State,
    notifications: Mutex<Vec<Notification>>,
    steps: Arc<StepWrites>,
}

#[derive(Default)]
pub struct StepWrites {
    pub created: Mutex<Vec<Step>>,
    pub updated: Mutex<Vec<StepUpdate>>,
}

pub fn mock_services_with_seeder() -> (GraphqlClient, MockSeeder) {
    let memory = Memory::default();
    let state = memory.state.clone();
    (memory.client(), MockSeeder { state })
}

pub fn record_steps(existing: Option<Step>) -> (GraphqlClient, Arc<StepWrites>) {
    let memory = Memory::default();
    if let Some(step) = existing {
        memory
            .state
            .lock()
            .unwrap()
            .steps
            .insert(step.id.unwrap(), step);
    }
    let writes = memory.steps.clone();
    (memory.client(), writes)
}

impl Memory {
    fn client(self) -> GraphqlClient {
        let mut client = GraphqlClient::new(SacrumConfig::new(
            "http://localhost:0".into(),
            "test".into(),
            "test".into(),
        ));
        client.memory = Some(Arc::new(self));
        client
    }

    pub(crate) async fn get_workflow_with_tasks(
        &self,
        id: WorkflowId,
    ) -> ServiceResult<WorkflowTasksBundle> {
        let workflow = self.get_workflow(id).await?;
        let tasks = self
            .list_tasks(&TaskFilter::new().with_workflow_id(id))
            .await?;
        Ok(WorkflowTasksBundle { workflow, tasks })
    }

    pub(crate) async fn import_workflow_bundle(
        &self,
        bundle: vertebrae_core::WorkflowBundleManifest,
    ) -> ServiceResult<WorkflowBundleImportResult> {
        bundle.validate().map_err(|error| {
            ServiceError::invalid_input(format!("workflow bundle validation failed: {error}"))
        })?;

        let mut state = self.state.lock().unwrap();
        let mut workflow_mappings = std::collections::BTreeMap::new();
        let mut step_mappings = std::collections::BTreeMap::new();

        for workflow in &bundle.workflows {
            let workflow_id = state.gen_id();
            state.workflows.insert(
                workflow_id,
                Workflow {
                    id: Some(workflow_id),
                    name: workflow.name.clone(),
                    description: workflow.description.clone(),
                    initial_step: None,
                    metadata: Default::default(),
                    order: workflow.display_order,
                    is_default: workflow.is_default,
                    kanban_column: workflow.kanban_column.clone(),
                    factory_name: workflow.factory_name.clone(),
                    transitions: Vec::new(),
                    created_at: Some(Utc::now()),
                    updated_at: Some(Utc::now()),
                },
            );
            workflow_mappings.insert(workflow.workflow_ref.clone(), workflow_id);

            for step in &workflow.steps {
                let step_id = state.gen_id();
                let mut imported_step = Step::new(step.name.clone(), workflow_id);
                imported_step.id = Some(step_id);
                imported_step.goal = step.goal.clone();
                imported_step.kind = StepKind::from_wire(&step.step_type, step.config.clone())
                    .map_err(|e| ServiceError::validation_failed(e))?;
                imported_step.order = step.step_order;
                imported_step.persistence_options = step.persistence_options.clone();
                state.steps.insert(step_id, imported_step);
                step_mappings.insert(
                    StepAddress::new(workflow.workflow_ref.clone(), step.step_ref.clone()),
                    step_id,
                );
            }
        }

        Ok(WorkflowBundleImportResult {
            workflow_mappings,
            step_mappings,
            warnings: Vec::new(),
        })
    }

    pub(crate) async fn export_workflow_bundle(
        &self,
        _workflow_id: Option<WorkflowId>,
    ) -> ServiceResult<vertebrae_core::WorkflowBundleManifest> {
        Ok(vertebrae_core::WorkflowBundleManifest::empty())
    }

    pub(crate) async fn get_task_without_lookups(&self, id: TaskId) -> ServiceResult<Task> {
        self.get_task(id).await
    }

    pub(crate) async fn get_task_summary(&self, id: TaskId) -> ServiceResult<Task> {
        self.get_task(id).await
    }

    pub(crate) async fn get_task_title(&self, id: TaskId) -> ServiceResult<String> {
        Ok(self.get_task_summary(id).await?.title)
    }

    pub(crate) async fn get_task_titles(
        &self,
        ids: &[TaskId],
    ) -> ServiceResult<Vec<(TaskId, String)>> {
        let mut titles = Vec::with_capacity(ids.len());
        for id in ids {
            titles.push((*id, self.get_task_title(*id).await?));
        }
        Ok(titles)
    }

    pub(crate) async fn get_task_show_bundle(
        &self,
        _id: TaskId,
    ) -> ServiceResult<Option<TaskShowBundle>> {
        Ok(None)
    }

    pub(crate) async fn list_tasks_without_lookups(
        &self,
        filter: &TaskFilter,
    ) -> ServiceResult<Vec<Task>> {
        self.list_tasks(filter).await
    }

    pub(crate) async fn list_tasks_with_lookups(
        &self,
        filter: &TaskFilter,
        _workflow_names: Option<&std::collections::HashMap<WorkflowId, String>>,
        _step_names: Option<&std::collections::HashMap<StepId, String>>,
        _step_types: Option<&std::collections::HashMap<StepId, StepType>>,
    ) -> ServiceResult<Vec<Task>> {
        // Default: ignore the lookups and call list_tasks
        self.list_tasks(filter).await
    }

    pub(crate) async fn sync_dependencies(
        &self,
        task_id: TaskId,
        depends_on_ids: &[TaskId],
    ) -> ServiceResult<()> {
        let current = self.get_dependencies(task_id).await?;

        for existing_id in current.iter().filter(|id| !depends_on_ids.contains(id)) {
            self.remove_dependency(task_id, *existing_id).await?;
        }

        for desired_id in depends_on_ids.iter().filter(|id| !current.contains(id)) {
            self.add_dependency(task_id, *desired_id).await?;
        }

        Ok(())
    }

    pub(crate) async fn upsert_section(
        &self,
        id: TaskId,
        section: Section,
    ) -> ServiceResult<Section> {
        if section.section_type.is_single_instance() {
            self.remove_sections(id, section.section_type.clone(), None)
                .await?;
        }

        self.add_section(id, section).await
    }

    pub(crate) async fn set_code_refs(
        &self,
        id: TaskId,
        code_refs: &[CodeRef],
    ) -> ServiceResult<()> {
        self.remove_code_refs(id, None).await?;
        for code_ref in code_refs {
            self.add_code_ref(id, code_ref.clone()).await?;
        }
        Ok(())
    }
}
