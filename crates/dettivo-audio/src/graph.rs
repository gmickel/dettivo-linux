//! The PipeWire graph as the daemon sees it: a thread loop with a registry
//! listener collecting the audio nodes, and a metadata listener following
//! `default.audio.source` and `default.audio.sink`. One `Graph` lives for
//! one connection; captures are created on its loop, and a capture can
//! watch the defaults and the removal of the node it is pinned to. A
//! PipeWire that goes away clears the graph's `alive` flag, and the audio
//! service then connects a new graph.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use pipewire as pw;
use pw::context::ContextRc;
use pw::core::{CoreRc, PW_ID_CORE};
use pw::metadata::{Metadata, MetadataListener};
use pw::node::{Node as PwNode, NodeListener, NodeState};
use pw::registry::{Listener, RegistryRc};
use pw::thread_loop::ThreadLoopRc;
use pw::types::ObjectType;

use crate::CaptureError;
pub use crate::mic_activity::{ActiveMicApp, MicStream};
use crate::mic_activity::{active_apps, classify_input_stream, is_monitor_source};

/// What a capture whose PipeWire went away ends with.
pub const LOST: &str = "PipeWire went away";

/// The error PipeWire reports on the core when its socket closed.
const EPIPE: i32 = 32;

/// One audio node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// PipeWire object id.
    pub id: u32,
    /// `node.name`.
    pub name: String,
    /// `node.description`, or the name when absent.
    pub description: String,
    /// `Audio/Source` (a microphone-like input).
    pub is_source: bool,
    /// `Audio/Sink` (its monitor can be captured).
    pub is_sink: bool,
    /// Monitor source (captures desktop/sink output rather than a microphone).
    pub is_monitor: bool,
}

/// Shared state the loop callbacks write and the daemon reads.
#[derive(Debug, Default)]
pub struct State {
    /// Nodes by object id.
    pub nodes: BTreeMap<u32, Node>,
    /// Qualifying external input streams by PipeWire object id.
    pub mic_streams: BTreeMap<u32, MicStream>,
    /// Active PipeWire links (`link_id -> (output_node, input_node)`).
    pub links: BTreeMap<u32, (u32, u32)>,
    /// The node name `default.audio.source` names, when any.
    pub default_source: Option<String>,
    /// The node name `default.audio.sink` names, when any.
    pub default_sink: Option<String>,
}

/// Who wants to hear about default-source changes.
type DefaultWatcher = Sender<Option<String>>;

/// Who wants to hear about default-source, default-sink, node removals and
/// active microphone streams.
#[derive(Default)]
struct Watchers {
    source: Vec<DefaultWatcher>,
    sink: Vec<DefaultWatcher>,
    removed: Vec<Sender<String>>,
    mic_apps: Vec<Sender<Vec<ActiveMicApp>>>,
}

/// The live graph.
pub struct Graph {
    pub(crate) loop_: ThreadLoopRc,
    pub(crate) core: CoreRc,
    _context: ContextRc,
    _registry: RegistryRc,
    _listener: Listener,
    _core_listener: pw::core::Listener,
    /// True from the connection until PipeWire went away.
    pub(crate) alive: Arc<AtomicBool>,
    _metadata: Rc<RefCell<Option<(Metadata, MetadataListener)>>>,
    _stream_proxies: Rc<RefCell<HashMap<u32, (PwNode, NodeListener)>>>,
    state: Arc<Mutex<State>>,
    watchers: Arc<Mutex<Watchers>>,
}

impl Graph {
    /// Connects to PipeWire and starts following the graph. Returns
    /// `NoPipeWire` when the daemon socket is absent. `alive` is set now
    /// and cleared when PipeWire goes away, before any capture on this
    /// graph hears of it, so a capture can say why it ended.
    pub fn connect(alive: Arc<AtomicBool>) -> Result<Self, CaptureError> {
        pw::init();
        // SAFETY: the thread loop is the only PipeWire loop this process
        // runs; every PipeWire object below is created under its lock, and
        // `Drop for Graph` stops the loop first so no callback runs while
        // the objects held in the fields are dropped afterwards, which is
        // the ownership rule `ThreadLoopRc::new` asks the caller to keep.
        #[allow(unsafe_code)]
        let loop_ = unsafe { ThreadLoopRc::new(Some("dettivo-audio"), None) }
            .map_err(|e| CaptureError::NoPipeWire(e.to_string()))?;
        let guard = loop_.lock();
        let context =
            ContextRc::new(&loop_, None).map_err(|e| CaptureError::NoPipeWire(e.to_string()))?;
        let core = context
            .connect_rc(None)
            .map_err(|e| CaptureError::NoPipeWire(e.to_string()))?;
        // Registered before any stream exists, so it runs before the
        // streams' own reaction to the same core error.
        let alive_core = alive.clone();
        let core_listener = core
            .add_listener_local()
            .error(move |id, _seq, res, _message| {
                if id == PW_ID_CORE && res == -EPIPE {
                    alive_core.store(false, Ordering::SeqCst);
                }
            })
            .register();
        let registry = core
            .get_registry_rc()
            .map_err(|e| CaptureError::NoPipeWire(e.to_string()))?;
        let state = Arc::new(Mutex::new(State::default()));
        let watchers: Arc<Mutex<Watchers>> = Arc::new(Mutex::new(Watchers::default()));
        let metadata: Rc<RefCell<Option<(Metadata, MetadataListener)>>> =
            Rc::new(RefCell::new(None));
        let stream_proxies: Rc<RefCell<HashMap<u32, (PwNode, NodeListener)>>> =
            Rc::new(RefCell::new(HashMap::new()));

        let state_add = state.clone();
        let watchers_add = watchers.clone();
        let state_remove = state.clone();
        let watchers_remove = watchers.clone();
        let self_pid = std::process::id();
        let registry_for_bind = registry.clone();
        let metadata_slot = metadata.clone();
        let stream_proxies_add = stream_proxies.clone();
        let stream_proxies_remove = stream_proxies.clone();
        let state_meta = state.clone();
        let watchers_meta = watchers.clone();
        let listener = registry
            .add_listener_local()
            .global(move |global| {
                let Some(props) = global.props.as_ref() else {
                    return;
                };
                match global.type_ {
                    ObjectType::Node => {
                        let class = props.get("media.class").unwrap_or("");
                        let is_source = class == "Audio/Source";
                        let is_sink = class == "Audio/Sink";
                        if is_source || is_sink {
                            let name = props.get("node.name").unwrap_or("").to_string();
                            let description = props
                                .get("node.description")
                                .or_else(|| props.get("node.nick"))
                                .unwrap_or(&name)
                                .to_string();
                            let is_monitor = is_monitor_source(
                                &name,
                                props.get("device.class"),
                                props.get("media.role"),
                                props.get("stream.monitor"),
                            );
                            state_add
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .nodes
                                .insert(
                                    global.id,
                                    Node {
                                        id: global.id,
                                        name,
                                        description,
                                        is_source,
                                        is_sink,
                                        is_monitor,
                                    },
                                );
                        } else if let Some(app) = classify_input_stream(
                            class,
                            props.get("node.name").unwrap_or(""),
                            props.get("application.name"),
                            props.get("application.process.binary"),
                            props.get("application.process.id"),
                            props.get("stream.capture.sink"),
                            self_pid,
                        ) {
                            let id = global.id;
                            state_add
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .mic_streams
                                .insert(
                                    id,
                                    MicStream {
                                        app,
                                        running: false,
                                    },
                                );
                            if let Ok(proxy) = registry_for_bind.bind::<PwNode, _>(global) {
                                let st = state_add.clone();
                                let ws = watchers_add.clone();
                                let nl = proxy
                                    .add_listener_local()
                                    .info(move |info| {
                                        let running = matches!(info.state(), NodeState::Running);
                                        let snapshot = {
                                            let mut s =
                                                st.lock().unwrap_or_else(|p| p.into_inner());
                                            let Some(entry) = s.mic_streams.get_mut(&id) else {
                                                return;
                                            };
                                            if entry.running == running {
                                                return;
                                            }
                                            entry.running = running;
                                            active_apps(&s.mic_streams, &s.nodes, &s.links)
                                        };
                                        ws.lock()
                                            .unwrap_or_else(|p| p.into_inner())
                                            .mic_apps
                                            .retain(|w| w.send(snapshot.clone()).is_ok());
                                    })
                                    .register();
                                stream_proxies_add.borrow_mut().insert(id, (proxy, nl));
                            }
                        }
                    }
                    ObjectType::Link => {
                        let out_n = props
                            .get("link.output.node")
                            .and_then(|v| v.parse::<u32>().ok());
                        let in_n = props
                            .get("link.input.node")
                            .and_then(|v| v.parse::<u32>().ok());
                        if let (Some(o), Some(i)) = (out_n, in_n) {
                            let snapshot = {
                                let mut s = state_add.lock().unwrap_or_else(|p| p.into_inner());
                                s.links.insert(global.id, (o, i));
                                s.mic_streams
                                    .contains_key(&i)
                                    .then(|| active_apps(&s.mic_streams, &s.nodes, &s.links))
                            };
                            if let Some(snapshot) = snapshot {
                                watchers_add
                                    .lock()
                                    .unwrap_or_else(|p| p.into_inner())
                                    .mic_apps
                                    .retain(|w| w.send(snapshot.clone()).is_ok());
                            }
                        }
                    }
                    ObjectType::Metadata => {
                        if props.get("metadata.name") != Some("default") {
                            return;
                        }
                        let Ok(proxy) = registry_for_bind.bind::<Metadata, _>(global) else {
                            return;
                        };
                        let state_prop = state_meta.clone();
                        let watchers_prop = watchers_meta.clone();
                        let listener = proxy
                            .add_listener_local()
                            .property(move |_subject, key, _type, value| {
                                let is_source = key == Some("default.audio.source");
                                if !is_source && key != Some("default.audio.sink") {
                                    return 0;
                                }
                                let name = value.and_then(|v| {
                                    serde_json::from_str::<serde_json::Value>(v)
                                        .ok()
                                        .and_then(|j| j["name"].as_str().map(str::to_string))
                                });
                                let changed = {
                                    let mut s =
                                        state_prop.lock().unwrap_or_else(|p| p.into_inner());
                                    let slot = if is_source {
                                        &mut s.default_source
                                    } else {
                                        &mut s.default_sink
                                    };
                                    let changed = *slot != name;
                                    *slot = name.clone();
                                    changed
                                };
                                if changed {
                                    let mut ws =
                                        watchers_prop.lock().unwrap_or_else(|p| p.into_inner());
                                    let list = if is_source {
                                        &mut ws.source
                                    } else {
                                        &mut ws.sink
                                    };
                                    list.retain(|w| w.send(name.clone()).is_ok());
                                }
                                0
                            })
                            .register();
                        *metadata_slot.borrow_mut() = Some((proxy, listener));
                    }
                    _ => {}
                }
            })
            .global_remove(move |id| {
                stream_proxies_remove.borrow_mut().remove(&id);
                let (removed_node, mic_snapshot) = {
                    let mut s = state_remove.lock().unwrap_or_else(|p| p.into_inner());
                    let node = s.nodes.remove(&id);
                    let removed_stream = s.mic_streams.remove(&id).is_some();
                    let removed_link = s
                        .links
                        .remove(&id)
                        .is_some_and(|(_, in_n)| s.mic_streams.contains_key(&in_n));
                    let mic = (removed_stream || removed_link)
                        .then(|| active_apps(&s.mic_streams, &s.nodes, &s.links));
                    (node, mic)
                };
                if removed_node.is_some() || mic_snapshot.is_some() {
                    let mut ws = watchers_remove.lock().unwrap_or_else(|p| p.into_inner());
                    if let Some(node) = removed_node {
                        ws.removed.retain(|w| w.send(node.name.clone()).is_ok());
                    }
                    if let Some(snapshot) = mic_snapshot {
                        ws.mic_apps.retain(|w| w.send(snapshot.clone()).is_ok());
                    }
                }
            })
            .register();
        alive.store(true, Ordering::SeqCst);
        drop(guard);
        loop_.start();
        // Let the initial registry enumeration land before answering.
        std::thread::sleep(std::time::Duration::from_millis(150));
        Ok(Self {
            loop_,
            core,
            _context: context,
            _registry: registry,
            _listener: listener,
            _core_listener: core_listener,
            alive,
            _metadata: metadata,
            _stream_proxies: stream_proxies,
            state,
            watchers,
        })
    }

    /// A snapshot of the nodes, active mic streams, links and defaults.
    pub fn snapshot(&self) -> State {
        let s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        State {
            nodes: s.nodes.clone(),
            mic_streams: s.mic_streams.clone(),
            links: s.links.clone(),
            default_source: s.default_source.clone(),
            default_sink: s.default_sink.clone(),
        }
    }

    /// External applications actively capturing from a microphone.
    pub fn active_mic_apps(&self) -> Vec<ActiveMicApp> {
        let s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        active_apps(&s.mic_streams, &s.nodes, &s.links)
    }

    /// The node the default sink resolves to (its monitor is the system
    /// track), or any sink when the metadata names none.
    pub fn default_sink_node(&self) -> Option<Node> {
        let s = self.snapshot();
        match &s.default_sink {
            Some(name) => s.nodes.values().find(|n| &n.name == name).cloned(),
            None => s.nodes.values().find(|n| n.is_sink).cloned(),
        }
    }

    /// The node the default source resolves to.
    pub fn default_node(&self) -> Option<Node> {
        let s = self.snapshot();
        let name = s.default_source?;
        s.nodes.values().find(|n| n.name == name).cloned()
    }

    /// The node with `name`.
    pub fn node_named(&self, name: &str) -> Option<Node> {
        self.snapshot()
            .nodes
            .values()
            .find(|n| n.name == name)
            .cloned()
    }

    /// A channel that receives every change of the default source.
    pub fn watch_default(&self) -> Receiver<Option<String>> {
        let (tx, rx) = mpsc::channel();
        self.watchers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .source
            .push(tx);
        rx
    }

    /// A channel that receives every change of the default sink.
    pub fn watch_default_sink(&self) -> Receiver<Option<String>> {
        let (tx, rx) = mpsc::channel();
        self.watchers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .sink
            .push(tx);
        rx
    }

    /// A channel that receives the name of every audio node that leaves
    /// the graph (a device unplugged, a null sink unloaded).
    pub fn watch_removed(&self) -> Receiver<String> {
        let (tx, rx) = mpsc::channel();
        self.watchers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .removed
            .push(tx);
        rx
    }
    /// A channel that receives the updated external mic-app list whenever
    /// an input stream enters or leaves the PipeWire graph.
    pub fn watch_mic_apps(&self) -> Receiver<Vec<ActiveMicApp>> {
        let (tx, rx) = mpsc::channel();
        self.watchers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .mic_apps
            .push(tx);
        rx
    }
}

impl Drop for Graph {
    fn drop(&mut self) {
        self.loop_.stop();
    }
}
