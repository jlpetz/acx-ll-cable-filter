//! Each binary exports one effect so a host can discover and load it by file alone.
use std::cell::Cell;

use clack_extensions::audio_ports::*;
use clack_extensions::latency::{HostLatency, PluginLatency, PluginLatencyImpl};
use clack_extensions::params::{PluginAudioProcessorParams, PluginParams};
use clack_extensions::state::PluginState;
use clack_plugin::prelude::*;
use clack_plugin::process::ConstantMask;
use llcable_voice_dsp::eq::{EqSettings, StereoEq};
use llcable_voice_dsp::{SAMPLE_RATES, Scream, VoiceColour};

mod params;
use params::{Parameters, SPECS};

pub struct CablePlugin<const K: usize>;
pub type EqPlugin = CablePlugin<0>;
pub type VoiceColourPlugin = CablePlugin<1>;
pub type ScreamPlugin = CablePlugin<2>;

impl<const K: usize> Plugin for CablePlugin<K> {
    type AudioProcessor<'a> = Processor<'a>;
    type Shared<'a> = Parameters;
    type MainThread<'a> = Main<'a>;

    fn declare_extensions(builder: &mut PluginExtensions<Self>, _: Option<&Self::Shared<'_>>) {
        builder.register::<PluginAudioPorts>().register::<PluginParams>().register::<PluginState>().register::<PluginLatency>();
    }
}

impl<const K: usize> DefaultPluginFactory for CablePlugin<K> {
    fn get_descriptor() -> PluginDescriptor {
        use clack_plugin::plugin::features::{AUDIO_EFFECT, EQUALIZER, PITCH_SHIFTER, STEREO};
        let spec = &SPECS[K];
        PluginDescriptor::new(spec.id, spec.name)
            .with_vendor("LLCable")
            .with_version(env!("CARGO_PKG_VERSION"))
            .with_description(spec.description)
            .with_url("https://github.com/jlpetz/acx-ll-cable-filter")
            .with_features([AUDIO_EFFECT, STEREO, if K == 0 { EQUALIZER } else { PITCH_SHIFTER }])
    }

    fn new_shared(_: HostSharedHandle<'_>) -> Result<Parameters, PluginError> {
        Ok(Parameters::new(K))
    }

    fn new_main_thread<'a>(host: HostMainThreadHandle<'a>, shared: &'a Parameters) -> Result<Main<'a>, PluginError> {
        Ok(Main { host, shared, latency: Cell::new(0) })
    }
}

pub struct Main<'a> {
    host: HostMainThreadHandle<'a>,
    shared: &'a Parameters,
    latency: Cell<u32>,
}

impl<'a> PluginMainThread<'a, Parameters> for Main<'a> {}

impl PluginLatencyImpl for Main<'_> {
    fn get(&self) -> u32 {
        self.latency.get()
    }
}

impl PluginAudioPortsImpl for Main<'_> {
    fn count(&self, _: bool) -> u32 {
        1
    }

    fn get(&self, index: u32, input: bool, writer: &mut AudioPortInfoWriter) {
        if index == 0 {
            writer.set(&AudioPortInfo {
                id: ClapId::new(0),
                name: if input { b"Stereo In" } else { b"Stereo Out" },
                channel_count: 2,
                flags: AudioPortFlags::IS_MAIN,
                port_type: Some(AudioPortType::STEREO),
                in_place_pair: Some(ClapId::new(0)),
            });
        }
    }
}

enum Effect {
    Eq(StereoEq),
    Colour([VoiceColour; 2]),
    Scream([Scream; 2]),
}

impl Effect {
    fn latency_frames(&self) -> u32 {
        match self {
            Self::Eq(_) => 0,
            Self::Colour(pair) => pair[0].latency_frames(),
            Self::Scream(pair) => pair[0].latency_frames(),
        }
    }

    fn process_channel(&mut self, channel: usize, samples: &mut [f32]) {
        match self {
            Self::Eq(dsp) => dsp.process_channel(channel, samples),
            Self::Colour(pair) => pair[channel].process(samples),
            Self::Scream(pair) => pair[channel].process(samples),
        }
    }

    fn set(&mut self, [x, y, z]: [f32; 3]) -> Result<(), PluginError> {
        match self {
            Self::Eq(dsp) => dsp.set(EqSettings { low_db: x, mid_db: y, high_db: z }).map_err(PluginError::Message)?,
            Self::Colour(pair) => pair.iter_mut().for_each(|p| p.set(x, y)),
            Self::Scream(pair) => pair.iter_mut().for_each(|p| p.set(x, y)),
        }
        Ok(())
    }

    fn reset(&mut self) {
        match self {
            Self::Eq(dsp) => dsp.reset(),
            Self::Colour(pair) => pair.iter_mut().for_each(VoiceColour::reset),
            Self::Scream(pair) => pair.iter_mut().for_each(Scream::reset),
        }
    }
}

pub struct Processor<'a> {
    shared: &'a Parameters,
    effect: Effect,
    applied: [f32; 3],
}

impl<'a> PluginAudioProcessor<'a, Parameters, Main<'a>> for Processor<'a> {
    fn activate(
        _: HostAudioProcessorHandle<'a>, main: &Main, shared: &'a Parameters, config: PluginAudioConfiguration,
    ) -> Result<Self, PluginError> {
        let rate = config.sample_rate;
        if !SAMPLE_RATES.contains(&rate) {
            return Err(PluginError::Message("Sample rate outside the supported range"));
        }
        let mut effect = match shared.kind {
            0 => Effect::Eq(StereoEq::new(rate)),
            1 => Effect::Colour(std::array::from_fn(|_| VoiceColour::new(rate))),
            _ => Effect::Scream(std::array::from_fn(|_| Scream::new(rate))),
        };
        let applied = shared.audio_values();
        effect.set(applied)?;
        effect.reset();
        let latency = effect.latency_frames();
        if main.latency.replace(latency) != latency
            && let Some(extension) = main.host.get_extension::<HostLatency>()
        {
            extension.changed(&main.host);
        }
        Ok(Self { shared, effect, applied })
    }

    fn reset(&mut self) {
        self.effect.reset();
    }

    fn process(&mut self, _: Process, mut audio: Audio, events: Events) -> Result<ProcessStatus, PluginError> {
        let frames = audio.frames_count() as usize;
        let mut port = audio.port_pair(0).ok_or(PluginError::Message("Missing stereo port"))?;
        port.output().ok_or(PluginError::Message("Missing output port"))?.set_constant_mask(ConstantMask::FULLY_DYNAMIC);
        let mut channels = port.channels()?.into_f32().ok_or(PluginError::Message("32-bit float audio required"))?;
        if channels.channel_pair_count() != 2 {
            return Err(PluginError::Message("Stereo input and output required"));
        }
        let mut buffers = channels.iter_mut();
        let (Some(left), Some(right)) = (buffers.next(), buffers.next()) else {
            return Err(PluginError::Message("Missing stereo channels"));
        };
        self.process_stereo([writable(left)?, writable(right)?], frames, events.input)?;
        // A dry input can precede delayed voice data. Keep being called so its tail is delivered.
        Ok(ProcessStatus::Continue)
    }
}

impl Processor<'_> {
    fn process_stereo(&mut self, mut output: [&mut [f32]; 2], frames: usize, events: &InputEvents) -> Result<(), PluginError> {
        for batch in events.batch() {
            for event in batch.events() {
                self.shared.apply(event);
            }
            let values = self.shared.audio_values();
            if self.applied != values {
                self.effect.set(values)?;
                self.applied = values;
            }
            let end = batch.next_batch_first_sample().unwrap_or(frames).min(frames);
            let start = batch.first_sample().min(end);
            for (channel, buf) in output.iter_mut().enumerate() {
                self.effect.process_channel(channel, &mut buf[start..end]);
            }
        }
        Ok(())
    }
}

fn writable(pair: ChannelPair<'_, f32>) -> Result<&mut [f32], PluginError> {
    match pair {
        ChannelPair::InPlace(buf) => Ok(buf),
        ChannelPair::InputOutput(input, output) => {
            output.copy_from_slice(input);
            Ok(output)
        }
        _ => Err(PluginError::Message("Unpaired input/output channel")),
    }
}

impl PluginAudioProcessorParams for Processor<'_> {
    fn flush(&mut self, input: &InputEvents, _: &mut OutputEvents) {
        for event in input {
            self.shared.apply(event);
        }
    }
}

#[cfg(test)]
mod tests {
    use clack_plugin::events::event_types::ParamValueEvent;

    use super::*;

    #[test]
    fn automation_changes_only_the_samples_at_and_after_each_offset_on_both_channels() {
        let shared = Parameters::new(0);
        let mut plugin = Processor { shared: &shared, effect: Effect::Eq(StereoEq::new(48_000.)), applied: [0.; 3] };
        let left = std::array::from_fn::<_, 83, _>(|i| (i as f32 * 0.17).sin() * 0.27);
        let right = std::array::from_fn::<_, 83, _>(|i| (i as f32 * 0.23).cos() * 0.31);
        let (mut l, mut r) = (left, right);
        let change = |at, id, v| ParamValueEvent::new(at, ClapId::new(id), Pckn::match_all(), v);
        let automation = [change(17, 1, -9.), change(41, 0, 12.), change(41, 2, 3.), change(59, 1, 0.)];
        plugin.process_stereo([&mut l, &mut r], 83, &InputEvents::from_buffer(&automation)).unwrap();
        let mut native = StereoEq::new(48_000.);
        let mut expected: [_; 83] = std::array::from_fn(|i| [left[i], right[i]]);
        for (range, [low_db, mid_db, high_db]) in [(17..41, [0., -9., 0.]), (41..59, [12., -9., 3.]), (59..83, [12., 0., 3.])] {
            native.set(EqSettings { low_db, mid_db, high_db }).unwrap();
            native.process_stereo(&mut expected[range]);
        }
        assert_eq!(expected, std::array::from_fn(|i| [l[i], r[i]]));
    }
}
