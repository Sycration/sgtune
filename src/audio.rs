//! Audio output through cpal, or through PulseAudio if that fails. Without a usable device the
//! engine is run against a timer, so that editing and playback display still work.

use crate::engine::{Engine, Link, pair};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, ErrorKind, FromSample, SampleFormat, SizedSample, StreamConfig, SupportedBufferSize};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
pub struct Options {
    /// Part of a device name; the default device is used when it is not set.
    pub device: Option<String>,
    pub buffer: Option<u32>,
    pub silent: bool,
}

enum Out {
    Stream(#[allow(dead_code)] cpal::Stream),
    #[cfg(any(target_os = "linux", target_os = "android"))]
    Pulse(#[allow(dead_code)] crate::pulse::Output),
    Timer(Arc<AtomicBool>),
}

pub struct Audio {
    _out: Out,
    pub link: Link,
    pub sr: f32,
    pub name: String,
    /// Why there is no sound, if there is none.
    pub problem: Option<String>,
}

impl Drop for Audio {
    fn drop(&mut self) {
        log!(Audio, "close", name = self.name);
        if let Out::Timer(stop) = &self._out {
            stop.store(true, Relaxed);
        }
    }
}

/// Calls cpal. In Termux there is no Java context, which is reported by cpal with a panic. After
/// that it is not called again, since the terminal is reset by the panic hook of the interface.
fn guarded<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    static BROKEN: AtomicBool = AtomicBool::new(false);
    let failed = || Err("the audio system could not be started".into());
    if BROKEN.load(Relaxed) {
        return failed();
    }
    // The message of the panic would be printed, although the failure is handled.
    let hook = cfg!(target_os = "android").then(std::panic::take_hook);
    if hook.is_some() {
        std::panic::set_hook(Box::new(|_| {}));
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    if let Some(h) = hook {
        std::panic::set_hook(h);
    }
    result.unwrap_or_else(|_| {
        BROKEN.store(true, Relaxed);
        failed()
    })
}

pub fn devices() -> Vec<String> {
    let list = guarded(|| {
        let list = cpal::default_host().output_devices().map_err(|e| e.to_string())?;
        Ok(list.filter_map(|d| Some(d.description().ok()?.name().to_string())).collect::<Vec<_>>())
    });
    let list = list.unwrap_or_default();
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if list.is_empty() {
        return crate::pulse::devices();
    }
    list
}

pub fn open(opt: &Options) -> Audio {
    log!(Audio, "open device", name = opt.device, buffer = opt.buffer, silent = opt.silent);
    if opt.silent {
        return timer(None);
    }
    match guarded(|| stream(opt)) {
        Ok(a) => a,
        Err(e) => fallback(opt, e),
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn fallback(opt: &Options, problem: String) -> Audio {
    log!(Audio, "open device", system = "cpal", error = problem);
    match crate::pulse::open(opt.device.as_deref(), opt.buffer) {
        Ok(p) => Audio { _out: Out::Pulse(p.out), link: p.link, sr: p.sr, name: p.name, problem: None },
        // On Android the first problem is always the same, and only the second can be solved.
        Err(e) if cfg!(target_os = "android") || e == problem => timer(Some(e)),
        Err(e) => timer(Some(format!("{}; {e}", problem.trim_end_matches('.')))),
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn fallback(_: &Options, problem: String) -> Audio {
    timer(Some(problem))
}

fn timer(problem: Option<String>) -> Audio {
    log!(Audio, "open device", name = "no output", error = problem);
    let sr = 48000.0;
    let (mut engine, link) = pair(sr);
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    std::thread::spawn(move || {
        let mut buf = [0.0f32; 960];
        let mut due = Instant::now();
        while !flag.load(Relaxed) {
            engine.process(&mut buf, 2, |x| x);
            due += Duration::from_millis(10);
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
        }
    });
    Audio { _out: Out::Timer(stop), link, sr, name: "no output".into(), problem }
}

fn stream(opt: &Options) -> Result<Audio, String> {
    let host = cpal::default_host();
    let device = match &opt.device {
        Some(want) => {
            let want = want.to_lowercase();
            let mut all = host.output_devices().map_err(|e| e.to_string())?;
            all.find(|d| d.description().is_ok_and(|d| d.name().to_lowercase().contains(&want)))
                .ok_or(format!("no output device matches \"{want}\""))?
        }
        None => host.default_output_device().ok_or("no output device")?,
    };
    let name = device.description().map(|d| d.name().to_string()).unwrap_or_default();
    let supported = device.default_output_config().map_err(|e| e.to_string())?;
    let format = supported.sample_format();
    let mut size = opt.buffer.unwrap_or(512);
    if let SupportedBufferSize::Range { min, max } = *supported.buffer_size() {
        size = size.clamp(min, max.max(min));
    }
    let mut config: StreamConfig = supported.into();
    let mut last = String::new();
    for buffer in [BufferSize::Fixed(size), BufferSize::Default] {
        config.buffer_size = buffer;
        let sr = config.sample_rate as f32;
        let (engine, link) = pair(sr);
        let built = match format {
            SampleFormat::F32 => start::<f32>(&device, config, engine),
            SampleFormat::F64 => start::<f64>(&device, config, engine),
            SampleFormat::I16 => start::<i16>(&device, config, engine),
            SampleFormat::U16 => start::<u16>(&device, config, engine),
            SampleFormat::I24 => start::<cpal::I24>(&device, config, engine),
            SampleFormat::I32 => start::<i32>(&device, config, engine),
            SampleFormat::U8 => start::<u8>(&device, config, engine),
            other => {
                log!(Audio, "open device", format = other, error = "unsupported sample format");
                return Err(format!("the sample format {other} is not supported"));
            }
        };
        match built {
            Ok(s) => {
                log!(Audio, "open device", name = name, sr = sr, format = format, buffer = buffer);
                return Ok(Audio { _out: Out::Stream(s), link, sr, name, problem: None });
            }
            Err(e) => {
                log!(Audio, "open device", buffer = buffer, error = e.to_string());
                last = e.to_string()
            }
        }
    }
    Err(last)
}

fn start<T>(device: &cpal::Device, config: StreamConfig, mut engine: Engine) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32> + Send + 'static,
{
    let channels = config.channels as usize;
    let sr = config.sample_rate as f32;
    let shared = engine.shared.clone();
    let on_error = engine.shared.clone();
    let stream = device.build_output_stream(
        config,
        move |out: &mut [T], info: &cpal::OutputCallbackInfo| {
            let begin = Instant::now();
            flush_denormals();
            engine.process(out, channels, T::from_sample);
            let budget = (out.len() / channels.max(1)) as f32 / sr;
            shared.set_load(begin.elapsed().as_secs_f32() / budget.max(1e-6));
            let ts = info.timestamp();
            let wait = ts.playback.saturating_duration_since(ts.callback);
            shared.latency_us.store(wait.as_micros().min(500_000) as u32, Relaxed);
        },
        move |e| match e.kind() {
            ErrorKind::Xrun => {
                on_error.xruns.fetch_add(1, Relaxed);
            }
            ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied => {
                log!(Audio, "error", error = e.to_string());
            }
            _ => {
                log!(Audio, "lose device", error = e.to_string());
                on_error.lost.store(true, Relaxed)
            }
        },
        None,
    )?;
    stream.play()?;
    Ok(stream)
}

/// Decaying tails otherwise reach subnormal numbers, which are slow on many processors.
pub fn flush_denormals() {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        let mut csr: u32 = 0;
        std::arch::asm!("stmxcsr [{}]", in(reg) &mut csr);
        csr |= 0x8040;
        std::arch::asm!("ldmxcsr [{}]", in(reg) &csr);
    }
    #[cfg(target_arch = "aarch64")]
    unsafe {
        let mut fpcr: u64;
        std::arch::asm!("mrs {}, fpcr", out(reg) fpcr);
        fpcr |= 1 << 24;
        std::arch::asm!("msr fpcr, {}", in(reg) fpcr);
    }
}
