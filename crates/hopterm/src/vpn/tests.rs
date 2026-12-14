//! Drive the Connect pipeline with fixed replies, one stage at a time. No
//! request leaves the test: local helpers refuse in tests and the harness
//! tab has no live SSH session behind it.
use super::*;

impl Stage {
    fn name(&self) -> &'static str {
        match self {
            Self::Probe => "Probe",
            Self::ToolsStop => "ToolsStop",
            Self::ToolsInstall => "ToolsInstall",
            Self::Resolve => "Resolve",
            Self::Check => "Check",
            Self::Leftover => "Leftover",
            Self::Package => "Package",
            Self::Install => "Install",
            Self::Prepare => "Prepare",
            Self::LocalIdentity => "LocalIdentity",
            Self::LocalStop => "LocalStop",
            Self::RemoteIdentity(_) => "RemoteIdentity",
            Self::GatewayStart(_) => "GatewayStart",
            Self::ClientStart(_) => "ClientStart",
            Self::Verify(_) => "Verify",
            Self::Poll(..) => "Poll",
            Self::Sleep(..) => "Sleep",
            Self::LocalStatus(_) => "LocalStatus",
            Self::UndoClient { .. } => "UndoClient",
            Self::UndoGateway => "UndoGateway",
            Self::DisconnectClient => "DisconnectClient",
            Self::DisconnectGateway => "DisconnectGateway",
            Self::GatewayStatus => "GatewayStatus",
            Self::GatewayStop => "GatewayStop",
            Self::ClientStatus => "ClientStatus",
            Self::ClientStop => "ClientStop",
            Self::RemoveRules => "RemoveRules",
            Self::Refresh { .. } => "Refresh",
        }
    }
}

impl Panel {
    fn first_gateway(app: &App) -> Gateway {
        Gateway::for_tab(&app.tabs[0], app).expect("a trusted SSH tab")
    }
    /// Press Connect (or Set up gateway) for the first tab. On Windows the
    /// tools probe answers "current" in tests.
    pub(crate) fn test_connect(&mut self, app: &App, setup: bool) {
        set_link(None);
        let goal = if setup { Goal::Setup } else { Goal::Connect };
        self.connect(app, Self::first_gateway(app), goal);
        if self.test_stage() == Some("Probe") {
            self.test_finish_thread(app);
        }
    }
    pub(crate) fn test_disconnect(&mut self, app: &App) {
        self.disconnect(Some(Self::first_gateway(app)));
    }
    pub(crate) fn test_stage(&self) -> Option<&'static str> {
        self.waiting.as_ref().map(|(s, _)| s.name())
    }
    /// Answer the request the pipeline is waiting for.
    pub(crate) fn test_reply(&mut self, app: &App, reply: Result<&[u8], &str>) {
        let (stage, _) = self.waiting.take().expect("a pending request");
        self.deliver(app, stage, reply.map(<[u8]>::to_vec).map_err(String::from));
    }
    /// Let a test-safe worker thread (probe, refusal) finish and deliver.
    pub(crate) fn test_finish_thread(&mut self, app: &App) {
        let (stage, rx) = self.waiting.take().expect("a pending request");
        let reply = rx
            .recv_timeout(Duration::from_secs(10))
            .unwrap_or_else(|_| Err(LOST.into()));
        self.deliver(app, stage, reply);
    }
    pub(crate) fn test_plan(&self) -> Option<Plan> {
        self.job.as_ref().and_then(|j| j.plan.clone())
    }
    pub(crate) fn test_asks_password(&self) -> bool {
        matches!(self.ask, Some(Ask::Password))
    }
    pub(crate) fn test_asks_new_key(&self) -> bool {
        matches!(self.ask, Some(Ask::NewKey(..)))
    }
    pub(crate) fn test_trust_new_key(&mut self, app: &App) {
        let Some(Ask::NewKey(pair, _)) = self.ask.take() else {
            panic!("no key question")
        };
        self.job.as_mut().unwrap().trust_new_key = true;
        self.start_gateway(app, *pair).unwrap();
    }
    pub(crate) fn test_password(&mut self, app: &App, password: &str) {
        let g = Self::first_gateway(app);
        let mut secret = crate::model::Secret::default();
        secret.push_str(password);
        self.admin = Some((g, secret));
        self.ask = None;
        self.check(app).unwrap();
    }
    pub(crate) fn test_connected() -> bool {
        link().is_some()
    }
    pub(crate) fn test_messages(&self) -> (&str, &str) {
        (&self.error, &self.note)
    }
    pub(crate) fn test_busy(&self) -> bool {
        self.job.is_some() || self.waiting.is_some()
    }
    pub(crate) fn test_pairings_on_disk(app: &App) -> Vec<String> {
        pairing::load(app.recovery.dir().unwrap())
            .unwrap()
            .into_iter()
            .map(|s| s.gateway)
            .collect()
    }
    pub(crate) fn test_identity(seed: u8) -> Vec<u8> {
        serde_json::to_vec(&pairing::tests::identity(seed)).unwrap()
    }
    pub(crate) fn test_fingerprint(seed: u8) -> String {
        pairing::tests::identity(seed).fingerprint()
    }
    pub(crate) fn test_set_dns(&mut self, app: &App, dns: &str) {
        self.prefs.set_dns(dns).unwrap();
        self.save_prefs(app);
    }
    pub(crate) fn test_set_networks(&mut self, app: &App, networks: Option<&str>) {
        self.prefs.networks = networks.map(String::from);
        self.save_prefs(app);
    }
    pub(crate) fn test_local_ports(&mut self, movable: bool) {
        self.local_ports = movable;
    }
    #[cfg(windows)]
    pub(crate) fn test_set_tools_for(&mut self, version: Option<&str>) {
        self.prefs.tools_for = version.map(String::from);
    }
    #[cfg(windows)]
    pub(crate) fn test_tools_for(app: &App) -> Option<String> {
        prefs::load(app.recovery.dir().unwrap()).tools_for
    }
    #[cfg(windows)]
    pub(crate) fn test_probe_result(&mut self, app: &App, tools: &[u8]) {
        set_link(None);
        self.connect(app, Self::first_gateway(app), Goal::Connect);
        assert_eq!(self.test_stage(), Some("Probe"));
        self.waiting = None;
        self.deliver(app, Stage::Probe, Ok(tools.to_vec()));
    }
}
