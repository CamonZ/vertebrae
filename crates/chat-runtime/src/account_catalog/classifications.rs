use super::*;

#[derive(Deserialize, Serialize)]
struct ClassifiedChat {
    classifications: Vec<Classification>,
    #[serde(flatten)]
    fields: serde_json::Map<String, Value>,
}

pub struct ClassificationTarget {
    project: String,
    chat_id: String,
    connection: String,
}

pub async fn load_classifications(
    ctx: &CatalogContext<'_>,
    project_path: &str,
    chat_id: &str,
) -> Result<(ClassificationTarget, Vec<Classification>), CommandError> {
    let project = project_id_for_path(&ctx.projects, project_path)?;
    let access = CatalogAccess::open(ctx).await?.ok_or_else(error)?;
    let catalog = load(&access.path(false).await?)?;
    let target = ClassificationTarget {
        project,
        chat_id: chat_id.into(),
        connection: access.client.connection_identity().into(),
    };
    let chat = target.read(&catalog)?;
    Ok((target, chat.classifications))
}

impl ClassificationTarget {
    fn read(&self, catalog: &Catalog) -> Result<ClassifiedChat, CommandError> {
        let record = catalog
            .chat(&self.project, &self.chat_id)
            .filter(|r| !r.tombstoned())
            .ok_or_else(error)?;
        ClassifiedChat::deserialize(record.visible()).map_err(|_| error())
    }

    pub async fn store(
        self,
        ctx: &CatalogContext<'_>,
        additions: Vec<Classification>,
    ) -> Result<CatalogSideEffects, CommandError> {
        let access = CatalogAccess::open(ctx).await?.ok_or_else(error)?;
        if access.client.connection_identity() != self.connection {
            return Err(error());
        }
        let mut store = DurableCatalog::load(access.path(false).await?)?;
        let mut chat = self.read(store.catalog())?;
        for entry in additions {
            chat.classifications
                .retain(|old| old.tool_id != entry.tool_id);
            chat.classifications.push(entry);
        }
        if chat.classifications.len() > 1024 {
            tracing::warn!(
                chat_id = self.chat_id,
                limit = 1024,
                "chat_classification_capacity"
            );
            return Err(error());
        }

        let project = &self.project;
        let before = review_threads::thread_changes(store.catalog(), project);
        if !store
            .apply(|catalog| enqueue(catalog, project, &self.chat_id, json!(chat)))
            .is_changed()
        {
            return Ok(CatalogSideEffects::default());
        }
        store.commit(SaveTrigger::Classifications)?;
        let _ = deliver_catalog(&access.client, project, &access.machine, &mut store).await;
        store.reload()?;
        let mut effects = CatalogSideEffects::default();
        review_threads::collect_thread_changes(project, before, &mut store, &mut effects).await;
        Ok(effects)
    }
}
