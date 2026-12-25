//! Running the tracing helper and collecting its data.

use anyhow::Context;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::IpAddr;
use std::path::PathBuf;
use std::process::{ChildStdin, Command, Stdio};
use trippy_gtk_protocol::{
    Command as TraceCommand, Event, FlowData, FlowSummary, Hop, TraceRequest, Update,
};

const HELPER: &str = "trippy-gtk-helper";

/// Find the helper next to the program, or where it is installed relative to it.
pub fn helper_path() -> anyhow::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let dir = exe.parent().context("program directory")?;
    ["", "../libexec/trippy-gtk", "../lib/trippy-gtk"]
        .iter()
        .map(|sub| dir.join(sub).join(HELPER))
        .find(|path| path.is_file())
        .and_then(|path| path.canonicalize().ok())
        .with_context(|| format!("{HELPER} is not installed (looked near {})", dir.display()))
}

/// A running trace. Tracing stops when this is dropped, as that closes the stdin of the helper.
pub struct Trace {
    pub request: TraceRequest,
    stdin: RefCell<ChildStdin>,
}

impl Trace {
    /// Start tracing. The receiver is closed once the helper has exited.
    pub fn start(request: TraceRequest) -> anyhow::Result<(Self, async_channel::Receiver<Event>)> {
        let path = helper_path()?;
        let mut child = Command::new(&path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .with_context(|| format!("failed to start {}", path.display()))?;
        let stdin = child.stdin.take().context("stdin")?;
        let stdout = child.stdout.take().context("stdout")?;
        let (sender, receiver) = async_channel::unbounded();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let event = serde_json::from_str(&line)
                    .unwrap_or_else(|err| Event::Failed(format!("invalid helper output: {err}")));
                if sender.send_blocking(event).is_err() {
                    break;
                }
            }
            let _ = child.wait();
        });
        let trace = Self {
            request,
            stdin: RefCell::new(stdin),
        };
        trace.send(&trace.request)?;
        Ok((trace, receiver))
    }

    /// Discard the data recorded by the helper.
    pub fn clear(&self) -> anyhow::Result<()> {
        self.send(&TraceCommand::Clear)
    }

    fn send(&self, message: &impl serde::Serialize) -> anyhow::Result<()> {
        let mut line = serde_json::to_vec(message)?;
        line.push(b'\n');
        self.stdin.borrow_mut().write_all(&line)?;
        Ok(())
    }
}

/// The identifier for the next trace, which must be unique among concurrent traces.
pub fn next_trace_id() -> u16 {
    thread_local!(static NEXT: Cell<u32> = Cell::new(std::process::id()));
    let id = NEXT.get();
    NEXT.set(id.wrapping_add(1));
    u16::try_from(id % u32::from(u16::MAX))
        .unwrap_or_default()
        .max(1)
}

/// All data received for a trace.
#[derive(Debug, Clone, Default)]
pub struct Data {
    pub source: Option<IpAddr>,
    pub round_flow: u64,
    pub flows: Vec<FlowSummary>,
    flow_data: HashMap<u64, FlowData>,
}

impl Data {
    pub fn apply(&mut self, update: Update) {
        if update.reset {
            self.flow_data.clear();
        }
        self.source = update.source.or(self.source);
        self.round_flow = update.round_flow;
        self.flows = update.flows;
        for flow in update.changed {
            self.flow_data.insert(flow.id, flow);
        }
    }

    pub fn flow(&self, id: u64) -> Option<&FlowData> {
        self.flow_data.get(&id)
    }

    pub fn hops(&self, flow: u64) -> &[Hop] {
        self.flow(flow).map_or(&[], |flow| &flow.hops)
    }

    pub fn target_ttl(&self, flow: u64) -> Option<u8> {
        self.flow(flow).map(|flow| flow.target_ttl)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_discards_old_flows() {
        let update = |reset, id| Update {
            reset,
            changed: vec![FlowData {
                id,
                ..FlowData::default()
            }],
            ..Update::default()
        };
        let mut data = Data::default();
        data.apply(update(true, 0));
        data.apply(update(false, 1));
        assert!(data.flow(0).is_some() && data.flow(1).is_some());
        data.apply(update(true, 0));
        assert!(data.flow(0).is_some() && data.flow(1).is_none());
    }
}
