use super::*;

#[cfg(test)]
pub(super) use vertebrae_chat_runtime::account_catalog::delivery::*;
pub(super) use vertebrae_chat_runtime::account_catalog::delivery::{is_discussion, parent_deleted};
#[cfg(test)]
mod tests;
/// Pending intents are already durable with stable mutation IDs before delivery
/// starts, so acknowledgements and conflict updates are persisted once per pass.
#[cfg(test)]
pub(super) async fn deliver(
    client: &GraphqlClient,
    project: &str,
    machine: &str,
    store: &mut DurableCatalog,
) -> Result<usize, CommandError> {
    let before = storage::encode(&store.catalog)?;
    let result = deliver_entries(client, project, machine, &mut store.catalog)
        .await
        .map_err(|_| error());
    if before != storage::encode(&store.catalog)? {
        store.pending = Mutation::Changed;
    }
    store.commit(SaveTrigger::DeliveryBatch)?;
    result
}

#[cfg(not(test))]
pub(super) async fn deliver(
    _client: &GraphqlClient,
    project: &str,
    _machine: &str,
    store: &mut DurableCatalog,
) -> Result<usize, CommandError> {
    use vertebrae_chat_runtime::{
        uds::UdsChatRuntimeClient, ChatRuntimeClient, ChatRuntimeCommand, ChatRuntimeCommandOutput,
    };
    if !store
        .catalog
        .records(project)
        .any(|(_, record)| record.is_pending())
    {
        return Ok(0);
    }
    store.commit(SaveTrigger::DeliveryBatch)?;
    let key = store
        .path
        .file_stem()
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_prefix("chat-catalog-"))
        .ok_or_else(error)?
        .to_owned();
    let socket =
        crate::local_chat::uds_bridge::resolve_daemon_socket_path().map_err(|_| error())?;
    let client = UdsChatRuntimeClient::connect(&socket)
        .await
        .map_err(|_| error())?;
    let result = client
        .send_command(ChatRuntimeCommand::DeliverCatalog {
            key,
            project: project.into(),
        })
        .await;
    store.reload()?;
    match result {
        Ok(ChatRuntimeCommandOutput::String(count)) => count.parse().map_err(|_| error()),
        _ => Err(error()),
    }
}
