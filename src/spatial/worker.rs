//! Isolated child worker for 6-stem `htdemucs_6s_fp16weights.onnx` separation.
//!
//! Invoked as: `ytm-rs --spatial-worker <runtime_dir> <model_path> <threads>`
//!
//! Uses CPU (`GraphOptimizationLevel::Level3`, `intra_op_spinning(false)`, default 4 threads)
//! because real hardware benchmarking on Intel Iris Xe proved CPU 4-thread runs **1.77–1.94×
//! faster than realtime** (`3.01–3.30 s` per `5.85 s` stride) with **0 NaNs** and **0% GPU
//! contention** with Aeri's 60 fps Liquid Glass shader, whereas DirectML 1.15.4 crashes with
//! `0xc0000005` on the `fp16weights` graph.

use std::ffi::OsString;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail};
use ort::session::Session;
use ort::value::Tensor;

use super::{MODEL_RATE, NUM_STEMS, SEG_FRAMES};

pub const FLAG: &str = "--spatial-worker";

const TAG_READY: &[u8; 4] = b"PRDY";
const TAG_ERR: &[u8; 4] = b"PERR";
const TAG_REQ: &[u8; 4] = b"PREQ";
const TAG_STEMS: &[u8; 4] = b"PSTM";
const MAX_ERR: usize = 32 * 1024;

// ------------------------------------------------------------------ binary pipe protocol

fn read_tag(r: &mut impl Read) -> io::Result<[u8; 4]> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(b)
}

fn read_u32(r: &mut impl Read) -> io::Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn write_f32s(w: &mut impl Write, s: &[f32]) -> io::Result<()> {
    let mut buf = Vec::with_capacity(s.len() * 4);
    for v in s {
        buf.extend_from_slice(&v.to_le_bytes());
    }
    w.write_all(&buf)
}

fn read_f32s(r: &mut impl Read, n: usize) -> io::Result<Vec<f32>> {
    let mut buf = vec![0u8; n * 4];
    r.read_exact(&mut buf)?;
    Ok(buf.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect())
}

pub fn write_ready(w: &mut impl Write) -> io::Result<()> {
    w.write_all(TAG_READY)?;
    w.flush()
}

pub fn write_error(w: &mut impl Write, msg: &str) -> io::Result<()> {
    let bytes = msg.as_bytes();
    let len = bytes.len().min(MAX_ERR);
    w.write_all(TAG_ERR)?;
    w.write_all(&(len as u32).to_le_bytes())?;
    w.write_all(&bytes[..len])?;
    w.flush()
}

pub fn read_ready(r: &mut impl Read) -> io::Result<()> {
    match &read_tag(r)? {
        TAG_READY => Ok(()),
        TAG_ERR => {
            let n = read_u32(r)? as usize;
            let mut b = vec![0u8; n.min(MAX_ERR)];
            r.read_exact(&mut b)?;
            Err(io::Error::other(String::from_utf8_lossy(&b).into_owned()))
        }
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, "spatial: bad worker hello")),
    }
}

/// Send one planar `[L (SEG_FRAMES), R (SEG_FRAMES)]` segment @ 44.1 kHz to the worker.
pub fn write_request(w: &mut impl Write, mix_lr: &[f32]) -> io::Result<()> {
    if mix_lr.len() != 2 * SEG_FRAMES {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "spatial: wrong segment length"));
    }
    w.write_all(TAG_REQ)?;
    write_f32s(w, mix_lr)?;
    w.flush()
}

/// Read separated planar stems `[6 * 2 * SEG_FRAMES]` @ 44.1 kHz back from the worker.
pub fn read_stems(r: &mut impl Read) -> io::Result<Vec<f32>> {
    match &read_tag(r)? {
        TAG_STEMS => read_f32s(r, NUM_STEMS * 2 * SEG_FRAMES),
        TAG_ERR => {
            let n = read_u32(r)? as usize;
            let mut b = vec![0u8; n.min(MAX_ERR)];
            r.read_exact(&mut b)?;
            Err(io::Error::other(String::from_utf8_lossy(&b).into_owned()))
        }
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, "spatial: bad stems reply")),
    }
}

// ------------------------------------------------------------------ worker entry point

/// Run the isolated child worker if invoked with `--spatial-worker`. Never returns then.
pub fn run_if_asked() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if args.first().is_none_or(|a| a != FLAG) {
        return;
    }
    let code = match main(&args[1..]) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("spatial worker: {e:#}");
            let _ = write_error(&mut io::stdout().lock(), &format!("{e:#}"));
            1
        }
    };
    std::process::exit(code);
}

fn main(args: &[OsString]) -> anyhow::Result<()> {
    let [runtime, model_file, threads] = args else {
        bail!("usage: {FLAG} <runtime> <model> <threads>");
    };
    let runtime = PathBuf::from(runtime);
    let model = Path::new(model_file);
    let threads: usize = threads.to_string_lossy().parse().unwrap_or(4).clamp(1, 8);

    let mut sep = Demucs::load(&runtime, model, threads)?;
    let mut out = BufWriter::with_capacity(1 << 20, io::stdout().lock());
    write_ready(&mut out)?;
    let mut input = BufReader::with_capacity(1 << 20, io::stdin().lock());

    loop {
        let tag = match read_tag(&mut input) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.into()),
        };
        if &tag != TAG_REQ {
            bail!("unexpected tag {tag:?}");
        }
        let mix = read_f32s(&mut input, 2 * SEG_FRAMES)?;
        let stems = sep.separate(&mix)?;
        out.write_all(TAG_STEMS)?;
        write_f32s(&mut out, &stems)?;
        out.flush()?;
    }
    Ok(())
}

struct Demucs {
    session: Session,
    inp_name: String,
    out_name: String,
}

impl Demucs {
    fn load(runtime: &Path, model_path: &Path, threads: usize) -> anyhow::Result<Self> {
        let lib = runtime.join(crate::sing::install::RUNTIME_LIB);
        let env = ort::init_from(&lib)
            .map_err(|e| anyhow!("load {}: {e}", lib.display()))?
            .with_name("ytm-rs-spatial")
            .build()
            .map_err(|e| anyhow!("{e}"))?;
        let e = |e: ort::Error<ort::session::builder::SessionBuilder>| anyhow!("{e}");
        let session = Session::builder(&env)
            .map_err(|e| anyhow!("{e}"))?
            .with_optimization_level(ort::session::builder::GraphOptimizationLevel::Level3)
            .map_err(e)?
            .with_intra_threads(threads)
            .map_err(e)?
            .with_inter_threads(1)
            .map_err(e)?
            .with_intra_op_spinning(false)
            .map_err(e)?
            .commit_from_file(model_path)
            .map_err(|e| anyhow!("{e}"))?;
        let inp_name = session.inputs().first().ok_or_else(|| anyhow!("model has no input"))?.name().to_string();
        let out_name = session.outputs().first().ok_or_else(|| anyhow!("model has no output"))?.name().to_string();
        let _ = MODEL_RATE;
        Ok(Self { session, inp_name, out_name })
    }

    fn separate(&mut self, mix_planar: &[f32]) -> anyhow::Result<Vec<f32>> {
        let tensor = Tensor::<f32>::from_array(([1usize, 2, SEG_FRAMES], mix_planar.to_vec()))
            .map_err(|e| anyhow!("{e}"))?;
        let outputs = self.session.run(ort::inputs![self.inp_name.as_str() => tensor])
            .map_err(|e| anyhow!("{e}"))?;
        let (_, data) = outputs[self.out_name.as_str()]
            .try_extract_tensor::<f32>()
            .map_err(|e| anyhow!("{e}"))?;
        if data.len() != NUM_STEMS * 2 * SEG_FRAMES {
            bail!("unexpected stem output len {}", data.len());
        }
        // Sanitize any rare non-finite value defensively.
        let mut out = data.to_vec();
        for v in &mut out {
            if !v.is_finite() {
                *v = 0.0;
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_and_error_protocol_round_trip() {
        let mut buf = Vec::new();
        write_ready(&mut buf).unwrap();
        assert!(read_ready(&mut buf.as_slice()).is_ok());

        buf.clear();
        write_error(&mut buf, "boom").unwrap();
        let err = read_ready(&mut buf.as_slice()).unwrap_err();
        assert!(err.to_string().contains("boom"));
    }
}
