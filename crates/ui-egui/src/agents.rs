//! Agents in the open window: the person lets agents into this window with File › Options ›
//! Agents › Let AI agents use this window; with the suite's `AI-MCP` flag, the ArtCraft Launcher's
//! switch decides instead.
//!
//! The switch, the control server, its token and the connection file `gridcraft-cli mcp` finds
//! the window by are the framework's (`craft_automation::agents::AgentSwitch` and `AgentLink`).
//! GridCraft supplies its agent settings (saved by the app, `options.agents`), runs the requests
//! that arrive with its own control methods (`control::poll`), and confines their file commands to
//! the agent folders: the folders set on the Agents page of File › Options, or
//! `Documents/ArtCraft/Agents/GridCraft` for an empty one.

use std::path::PathBuf;
use std::sync::Arc;

use craft_automation::agents::{AgentLink, AgentLinkStatus, AgentSettings, AgentSwitch, LinkProblem};
use craft_automation::control::{ControlChannel, ControlRequest};
use craft_ui::runtime::windows::WindowHost;
use gridcraft_engine::file_access::AutomationRoots;

/// The control method `gridcraft-cli mcp`'s `agent_folders` tool calls.
pub const FOLDERS_METHOD: &str = "agent.folders";

/// The `agent_folders` answer for the folders agent requests may use now: `null` for a direction
/// they may not use (the folder couldn't be opened, or the link doesn't run).
pub fn folders_answer(roots: &AutomationRoots) -> serde_json::Value {
    let mut folders = craft_control::agents::AgentFolders::default();
    folders.read = roots.read_root().map(std::path::Path::to_path_buf);
    folders.write = roots.write_root().map(std::path::Path::to_path_buf);
    craft_control::agents::folders_answer(&folders)
}

/// Saves the agent settings and the person's own consent (`connect_agents`) where
/// `gridcraft-cli mcp` reads them; `Err` says why it couldn't.
pub type SaveFn = Box<dyn Fn(&AgentSettings, bool) -> Result<(), String>>;

/// The agents link of the open window.
pub struct Agents {
    link: AgentLink,
    switch: AgentSwitch,
    settings: AgentSettings,
    /// Without the suite's `AI-MCP` flag, the person lets agents use this window (off by default).
    connect_agents: bool,
    save: SaveFn,
    channel: Option<ControlChannel>,
    /// What agent requests may open and save: nothing until the link runs.
    roots: Arc<AutomationRoots>,
    default_folder: Option<PathBuf>,
}

impl Agents {
    /// The link for the window, keeping its token and connection file in `settings_dir`, naming
    /// `app` (the version string) in the connection file, following `switch` with the saved
    /// `settings` and the person's saved consent `connect_agents`; `save` stores them when the
    /// Agents page changes them.
    pub fn new(settings_dir: Option<PathBuf>, app: String, switch: AgentSwitch, settings: AgentSettings, connect_agents: bool, save: SaveFn) -> Self {
        Self {
            link: AgentLink::new(settings_dir, app),
            switch,
            settings,
            connect_agents,
            save,
            channel: None,
            roots: AutomationRoots::none(),
            default_folder: craft_control::agents::default_folder("GridCraft"),
        }
    }

    /// The window was started with `--control`: `server` (the framework's control server, bound to
    /// that port) serves the whole run, the switch and the settings change nothing, and the Agents
    /// page says the launch options manage it. Its requests are confined like an agent's: to
    /// `folders` when the launch named them (`--automation-read-root`, `--automation-write-root`),
    /// otherwise to the agent folders.
    pub fn launched_with_control(
        mut self,
        server: craft_automation::server::Listening,
        requests: std::sync::mpsc::Receiver<ControlRequest>,
        folders: Option<craft_control::agents::AgentFolders>,
    ) -> Self {
        self.link = AgentLink::from_launch(server);
        self.channel = Some(ControlChannel::new(requests));
        let folders = folders.unwrap_or_else(|| self.settings.folders_with(self.default_folder.as_deref()));
        self.open_roots(&folders);
        self
    }

    /// Opens `folders` as the roots agent requests may use; a folder that can't be opened leaves
    /// no file access and is named on the Agents page.
    fn open_roots(&mut self, folders: &craft_control::agents::AgentFolders) {
        self.roots = match AutomationRoots::new(folders.read.as_deref(), folders.write.as_deref()) {
            Ok(roots) => roots.unwrap_or_else(AutomationRoots::none),
            Err(e) => {
                self.link.note(LinkProblem::App(format!("Agents can't open or save files: {e}")));
                AutomationRoots::none()
            }
        };
    }

    /// `default` replaces the default agent folder (tests).
    pub fn with_default_folder(mut self, default: Option<PathBuf>) -> Self {
        self.default_folder = default;
        self
    }

    /// The saved agent settings.
    pub fn settings(&self) -> &AgentSettings {
        &self.settings
    }

    /// Where the link stands, for the Agents page and `ui.inspect`.
    pub fn status(&self) -> &AgentLinkStatus {
        self.link.status()
    }

    /// The suite's `AI-MCP` flag: the launcher's switch decides, and the Agents page shows.
    pub fn mcp_flag(&self) -> bool {
        self.switch.mcp_flag()
    }

    /// The person's own consent: without the suite's `AI-MCP` flag, agents may use this window.
    pub fn connect_agents(&self) -> bool {
        self.connect_agents
    }

    /// Whether agents may use GridCraft now (`craft_control::agents::agents_allowed`): with the
    /// suite's `AI-MCP` flag the launcher's switch, without it [`Self::connect_agents`].
    pub fn allowed(&self) -> bool {
        self.switch.allows(self.connect_agents)
    }

    /// Saves `settings` and the person's own consent `connect_agents` together, each `None` keeping
    /// what is saved, and applies them on the next [`Self::sync`]. A failed save changes neither.
    pub fn set(&mut self, settings: Option<AgentSettings>, connect_agents: Option<bool>) -> Result<(), String> {
        let settings = settings.unwrap_or_else(|| self.settings.clone());
        let connect_agents = connect_agents.unwrap_or(self.connect_agents);
        (self.save)(&settings, connect_agents)?;
        self.settings = settings;
        self.connect_agents = connect_agents;
        Ok(())
    }

    /// Brings the link in line with the switch and the settings: the control server starts, moves
    /// or stops, and the agent folders are opened again when they changed.
    pub fn sync(&mut self, host: &WindowHost) {
        let allowed = self.allowed();
        let update = self.link.sync(allowed.then_some(&self.settings), host);
        if update.stopped {
            self.channel = None;
        }
        if let Some(requests) = update.requests {
            self.channel = Some(ControlChannel::new(requests));
        }
        if !update.changed {
            return;
        }
        if self.link.status().port.is_none() {
            self.roots = AutomationRoots::none();
            return;
        }
        let folders = self.settings.folders_with(self.default_folder.as_deref());
        self.open_roots(&folders);
    }

    /// The next agent request to run this frame, with the folders it may use. Requests whose
    /// client stopped waiting are answered and skipped.
    pub fn next_request(&mut self) -> Option<(ControlRequest, Arc<AutomationRoots>)> {
        let request = self.channel.as_mut()?.next_request()?;
        Some((request, self.roots.clone()))
    }

    /// The folders agent requests may open from and save to now.
    pub fn roots(&self) -> &Arc<AutomationRoots> {
        &self.roots
    }
}

impl crate::SheetApp {
    /// Runs one of the app's passes (`logic`, a window's `ui`): while input an agent queued is
    /// still being applied (`SheetApp::agent_input`), confined to that agent's folders, so a key
    /// or click it sent can't save outside them or change the agent settings.
    pub fn with_agent_input<T>(&mut self, pass: impl FnOnce(&mut Self) -> T) -> T {
        let roots = self.agent_input.clone();
        gridcraft_engine::file_access::confine(roots.as_ref(), || pass(self))
    }
}
