#[cfg(feature = "local-approval")]
mod approval;
mod broker;

use broker::Broker;
use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
        JsonObject, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig,
        Tool, ToolAnnotations,
    },
    schemars::{self, JsonSchema},
    service::RequestContext,
    transport::{async_rw::AsyncRwTransport, stdio_pipes},
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

const HOSTS: &str = "hopterm_hosts";
const HEALTH: &str = "hopterm_health";
const SERVICE: &str = "hopterm_service_status";
const RESTART: &str = "hopterm_restart_user_service";
// Bound child processes per server, including when clients issue parallel calls.
static PROBES: Semaphore = Semaphore::const_new(4);

async fn probe(
    request: impl Future<Output = Result<Value, &'static str>>,
) -> Result<Value, &'static str> {
    let _permit = PROBES.try_acquire().map_err(|_| "Probe limit reached")?;
    request.await
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Hosts {}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Health {
    alias: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ServiceStatus {
    alias: String,
    service: String,
}

fn definition<T: JsonSchema + 'static>(name: &'static str, description: &'static str) -> Tool {
    Tool::new(name, description, JsonObject::new())
        .with_input_schema::<T>()
        .with_annotations(
            ToolAnnotations::new()
                .read_only(name != RESTART)
                .destructive(name == RESTART)
                .idempotent(name != RESTART)
                .open_world(name != HOSTS),
        )
}

fn arguments<T: DeserializeOwned>(args: Option<JsonObject>) -> Result<T, ErrorData> {
    // Never echo a client's field names or values in an error.
    serde_json::from_value(Value::Object(args.unwrap_or_default()))
        .map_err(|_| ErrorData::invalid_params("Arguments do not match the tool schema", None))
}

struct HopTerm(Broker);

impl ServerHandler for HopTerm {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_server_info(
            Implementation::new(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION")),
        )
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let mut tools = vec![
            definition::<Hosts>(
                HOSTS,
                "List approved aliases, health access and service names.",
            ),
            definition::<Health>(HEALTH, "Read a resource snapshot for an approved alias."),
            definition::<ServiceStatus>(
                SERVICE,
                "Read one approved service's status. Use the exact alias and service from hopterm_hosts.",
            ),
        ];
        if self.0.restart_enabled() {
            tools.push(definition::<ServiceStatus>(
                RESTART,
                "Request one restart of an approved systemd user service. This can interrupt work or start an inactive service. Requires separate approval on the operator's desktop.",
            ));
        }
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        if request.input_responses.is_some() || request.request_state.is_some() {
            return Err(ErrorData::invalid_params("Unexpected continuation", None));
        }
        let result = match request.name.as_ref() {
            HOSTS => {
                let _: Hosts = arguments(request.arguments)?;
                Ok(json!({ "hosts": self.0.list() }))
            }
            HEALTH => {
                let Health { alias } = arguments(request.arguments)?;
                probe(self.0.health(&alias)).await
            }
            SERVICE => {
                let ServiceStatus { alias, service } = arguments(request.arguments)?;
                probe(self.0.service(&alias, &service)).await
            }
            #[cfg(feature = "local-approval")]
            RESTART if self.0.restart_enabled() => {
                let ServiceStatus { alias, service } = arguments(request.arguments)?;
                tokio::select! {
                    biased;
                    _ = _context.ct.cancelled() => Err("Cancelled. Check service state before retrying."),
                    result = probe(self.0.restart(&alias, &service)) => result,
                }
            }
            _ => return Err(ErrorData::invalid_params("Unknown tool", None)),
        };
        Ok(match result {
            Ok(value) => CallToolResult::structured(value),
            Err(message) => CallToolResult::error(vec![ContentBlock::text(message)]),
        }
        .into())
    }
}

fn main() -> Result<(), &'static str> {
    #[cfg(feature = "local-approval")]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == approval::ARG)
    {
        return approval::desktop();
    }
    serve()
}

#[tokio::main]
async fn serve() -> Result<(), &'static str> {
    let server = HopTerm(Broker::load()?);
    // Reserve stdout for JSON-RPC. No socket, listener or credential input.
    let (reader, writer) = stdio_pipes();
    let transport = AsyncRwTransport::new(reader, writer).with_max_line_length(64 * 1024);
    let running = server
        .serve(transport)
        .await
        .map_err(|_| "MCP initialization failed")?;
    running
        .waiting()
        .await
        .map_err(|_| "MCP transport failed")?;
    Ok(())
}
