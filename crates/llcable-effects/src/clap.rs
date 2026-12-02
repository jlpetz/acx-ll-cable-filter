//! Run a mono voice CLAP in the same isolated worker as the single-chain application.
use std::path::Path;

use llcable_routing::{Effect, StageReading};
use nf_core::Block;
pub use nf_fx::{EffectInfo, FxControl, Parameter, inspect as inspect_clap};

use super::{Voice, VoiceModel};

struct Plugin {
    client: nf_fx::FxClient,
    control: nf_fx::FxControl,
}

impl VoiceModel for Plugin {
    fn intrinsic_delay_frames(&self) -> Option<usize> {
        Some(self.client.latency_frames() as usize)
    }

    fn process(&mut self, input: &Block, output: &mut Block) {
        // The worker has one hop to respond. FxClient supplies the matching delayed dry block on a miss.
        self.client.process(input, output, false);
    }

    fn reading(&self) -> StageReading {
        StageReading { worker_misses: Some(self.control.missed_blocks()), ..Default::default() }
    }
}

/// Construct on a control thread. The mono adapter and isolated worker each buffer a hop, plus the plugin's declared delay.
pub fn clap_voice(path: &Path, plugin_id: Option<&str>, params: &[(u32, f64)]) -> Result<Effect, String> {
    clap_voice_controlled(path, plugin_id, params).map(|(effect, _)| effect)
}

/// Keep the control handle to change parameters while this effect and its audio history stay in the graph.
pub fn clap_voice_controlled(path: &Path, plugin_id: Option<&str>, params: &[(u32, f64)]) -> Result<(Effect, FxControl), String> {
    let client = nf_fx::FxClient::launch(path, plugin_id)?;
    for &(id, value) in params {
        if !client.set_parameter(id, value) {
            return Err(format!("Invalid parameter {id} for {}", client.info().name));
        }
    }
    let control = client.control();
    Ok((Voice::effect(Plugin { client, control: control.clone() }), control))
}
