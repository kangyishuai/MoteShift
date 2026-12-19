//! Time the existing connector, without another request or a second socket.
//! The default resolver, TLS behavior, timeout and transport remain intact.
use std::{
    sync::{Arc, OnceLock},
    time::Instant,
};
use ureq::unversioned::{
    resolver::DefaultResolver,
    transport::{ConnectionDetails, Connector, DefaultConnector},
};

#[derive(Debug, Clone, Default)]
pub(super) struct ConnectionTime(Arc<OnceLock<u64>>);

impl ConnectionTime {
    pub(super) fn agent(&self, config: ureq::config::Config) -> ureq::Agent {
        let measured = Observed {
            connector: DefaultConnector::default(),
            duration: self.clone(),
        };
        ureq::Agent::with_parts(config, measured, DefaultResolver::default())
    }

    pub(super) fn milliseconds(&self) -> Option<u64> {
        self.0.get().copied()
    }
}

#[derive(Debug)]
struct Observed {
    connector: DefaultConnector,
    duration: ConnectionTime,
}

impl Connector for Observed {
    type Out = <DefaultConnector as Connector>::Out;

    fn connect(
        &self,
        details: &ConnectionDetails<'_>,
        current: Option<()>,
    ) -> Result<Option<Self::Out>, ureq::Error> {
        let start = Instant::now();
        let opened = self.connector.connect(details, current)?;
        if opened.is_some() {
            let _ = self.duration.0.set(start.elapsed().as_millis() as u64);
        }
        Ok(opened)
    }
}
