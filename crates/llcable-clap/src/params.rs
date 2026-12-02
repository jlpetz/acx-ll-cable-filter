use std::ffi::CStr;
use std::fmt::{self, Write as _};
use std::io::{Read, Write};
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;

use clack_extensions::params::*;
use clack_extensions::state::PluginStateImpl;
use clack_plugin::events::spaces::CoreEventSpace;
use clack_plugin::prelude::*;
use clack_plugin::stream::{InputStream, OutputStream};
use clack_plugin::utils::Cookie;

use super::Main;

pub(super) struct Spec {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    params: &'static [(&'static [u8], f64)],
    min: f64,
    max: f64,
}

pub(super) const SPECS: [Spec; 3] = [
    Spec {
        id: "org.llcable.eq",
        name: "LLCable EQ",
        description: "180 Hz low shelf, 1 kHz mid and 5 kHz high shelf.",
        params: &[(b"Low", 0.), (b"Mid", 0.), (b"High", 0.)],
        min: -18.,
        max: 18.,
    },
    Spec {
        id: "org.llcable.voice-colour",
        name: "Voice Colour",
        description: "Lower or raise pitch and brighten or darken a voice.",
        params: &[(b"Pitch", 0.), (b"Tone", 0.)],
        min: -1.,
        max: 1.,
    },
    Spec {
        id: "org.llcable.scream",
        name: "Scream",
        description: "A low horror-radio voice with adjustable rasp.",
        params: &[(b"Depth", 0.6), (b"Rasp", 0.35)],
        min: 0.,
        max: 1.,
    },
];

pub struct Parameters {
    pub(super) kind: usize,
    values: [AtomicU64; 3],
}

impl Parameters {
    pub(super) fn new(kind: usize) -> Self {
        let spec = &SPECS[kind];
        Self { kind, values: std::array::from_fn(|i| AtomicU64::new(spec.params.get(i).map_or(0., |p| p.1).to_bits())) }
    }

    fn value(&self, i: usize) -> f64 {
        f64::from_bits(self.values[i].load(Relaxed))
    }

    pub(super) fn audio_values(&self) -> [f32; 3] {
        std::array::from_fn(|i| self.value(i) as f32)
    }

    pub(super) fn apply(&self, event: &UnknownEvent) {
        if let Some(CoreEventSpace::ParamValue(event)) = event.as_core_event()
            && event.pckn().matches_all()
            && let Some(id) = event.param_id()
        {
            let spec = &SPECS[self.kind];
            let i = id.get() as usize;
            let v = event.value();
            if i < spec.params.len() && v.is_finite() {
                self.values[i].store(v.clamp(spec.min, spec.max).to_bits(), Relaxed);
            }
        }
    }
}

impl PluginShared<'_> for Parameters {}

impl PluginMainThreadParams for Main<'_> {
    fn count(&self) -> u32 {
        SPECS[self.shared.kind].params.len() as u32
    }

    fn get_info(&self, index: u32, info: &mut ParamInfoWriter) {
        let spec = &SPECS[self.shared.kind];
        if let Some(&(name, default_value)) = spec.params.get(index as usize) {
            info.set(&ParamInfo {
                id: ClapId::new(index),
                flags: ParamInfoFlags::IS_AUTOMATABLE | ParamInfoFlags::REQUIRES_PROCESS,
                cookie: Cookie::empty(),
                name,
                module: b"",
                min_value: spec.min,
                max_value: spec.max,
                default_value,
            });
        }
    }

    fn get_value(&self, id: ClapId) -> Option<f64> {
        (id.get() < self.count()).then(|| self.shared.value(id.get() as usize))
    }

    fn value_to_text(&self, id: ClapId, value: f64, writer: &mut ParamDisplayWriter) -> fmt::Result {
        if id.get() >= self.count() || !value.is_finite() {
            return Err(fmt::Error);
        }
        if self.shared.kind == 0 { write!(writer, "{value:.3} dB") } else { write!(writer, "{value:.4}") }
    }

    fn text_to_value(&self, id: ClapId, text: &CStr) -> Option<f64> {
        let spec = &SPECS[self.shared.kind];
        let s = text.to_str().ok()?.trim();
        let s = if self.shared.kind == 0 { s.strip_suffix("dB").unwrap_or(s).trim() } else { s };
        let value: f64 = s.parse().ok()?;
        (id.get() < self.count() && (spec.min..=spec.max).contains(&value)).then_some(value)
    }

    fn flush(&self, input: &InputEvents, _: &mut OutputEvents) {
        for event in input {
            self.shared.apply(event);
        }
    }
}

impl PluginStateImpl for Main<'_> {
    fn save(&self, output: &mut OutputStream) -> Result<(), PluginError> {
        output.write_all(&[b'L', b'L', b'F', b'X', 1, self.shared.kind as u8])?;
        for i in 0..self.count() as usize {
            output.write_all(&self.shared.value(i).to_le_bytes())?;
        }
        Ok(())
    }

    fn load(&self, input: &mut InputStream) -> Result<(), PluginError> {
        let kind = self.shared.kind;
        let mut header = [0; 6];
        input.read_exact(&mut header)?;
        if header != [b'L', b'L', b'F', b'X', 1, kind as u8] {
            return Err(PluginError::Message("Unknown LLCable effect state"));
        }
        // Validate the entire preset before replacing any live control.
        let spec = &SPECS[kind];
        let mut values = [0.; 3];
        let used = &mut values[..spec.params.len()];
        for value in &mut *used {
            let mut bytes = [0; 8];
            input.read_exact(&mut bytes)?;
            *value = f64::from_le_bytes(bytes);
            if !(spec.min..=spec.max).contains(value) {
                return Err(PluginError::Message("Out-of-range parameter in effect state"));
            }
        }
        for (i, v) in used.iter().enumerate() {
            self.shared.values[i].store(v.to_bits(), Relaxed);
        }
        if let Some(params) = self.host.get_extension::<HostParams>() {
            params.rescan(&self.host, ParamRescanFlags::VALUES);
        }
        Ok(())
    }
}
