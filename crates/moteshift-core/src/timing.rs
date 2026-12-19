//! Stage measurements from one observer's monotonic clock. No body, path,
//! title, endpoint, error text or user-supplied label is part of the export.

/// Independent time intervals. Network denotes an observed round trip, not
/// a subtraction of clocks on different computers.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Stage {
    /// Recording requested to first usable frame.
    Capture,
    /// Observed round trip for an isolated transport probe.
    RoundTrip,
    /// Processing measured by one local model adapter.
    Model,
    /// Conditional write to verification at the target control.
    Display,
}

impl Stage {
    fn index(self) -> usize {
        match self {
            Self::Capture => 0,
            Self::RoundTrip => 1,
            Self::Model => 2,
            Self::Display => 3,
        }
    }
}

/// Each stage can be measured once per trace. An unobserved end stays absent.
#[derive(Default)]
pub struct Timings {
    elapsed: [Option<u64>; 4],
}

impl Timings {
    /// Record a complete span on the same monotonic clock. Refuse duplicates
    /// and clock inversions. Independent durations must not be summed as total time.
    pub fn record(&mut self, stage: Stage, start_ms: u64, end_ms: u64) -> bool {
        let slot = &mut self.elapsed[stage.index()];
        if slot.is_some() || end_ms < start_ms {
            return false;
        }
        *slot = Some(end_ms - start_ms);
        true
    }

    /// Duration in milliseconds, including a measured zero if applicable.
    pub fn duration(&self, stage: Stage) -> Option<u64> {
        self.elapsed[stage.index()]
    }

    /// Fixed-field JSON record. The caller decides locally whether to save it.
    pub fn export(&self) -> String {
        let values = self
            .elapsed
            .map(|value| value.map_or_else(|| "null".to_string(), |n| n.to_string()));
        format!(
            r#"{{"capture_ms":{},"round_trip_ms":{},"model_ms":{},"display_ms":{}}}"#,
            values[0], values[1], values[2], values[3]
        )
    }
}
