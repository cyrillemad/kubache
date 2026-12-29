//! Experiment-only checkpoint for a caller-supplied graph. No game save keys.
//! Compare the whole layout before loading any values. The decoder allocates
//! only according to the trusted graph. Rebuild reservations from jobs.
use super::{
    Error::{self, InvalidCheckpoint},
    Graph, Plant,
};

fn number(out: &mut Vec<u8>, value: u64) {
    out.extend(value.to_le_bytes());
}

// Accidental corruption check only. These are local simulation fixtures.
fn checksum(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf29ce484222325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
    })
}

impl Graph {
    fn layout(&self) -> Vec<u8> {
        let mut out = b"KMC\x01".to_vec();
        number(&mut out, self.buffers.len() as u64);
        for b in &self.buffers {
            number(&mut out, b.key.len() as u64);
            out.extend(b.key.as_bytes());
            number(&mut out, b.capacity);
        }
        number(&mut out, self.ops.len() as u64);
        for op in &self.ops {
            number(&mut out, u64::from(op.ticks));
            number(&mut out, op.inputs.len() as u64);
            for &(i, n) in op.inputs.iter().chain([&op.output]) {
                number(&mut out, i as u64);
                number(&mut out, n);
            }
        }
        out
    }

    pub fn restore(self, bytes: &[u8]) -> Result<Plant, Error> {
        let layout = self.layout();
        let data = bytes
            .strip_prefix(layout.as_slice())
            .ok_or(InvalidCheckpoint)?;
        if data.len() != 16 + 8 * self.buffers.len() + 24 * self.ops.len() {
            return Err(InvalidCheckpoint);
        }
        let (body, tag) = bytes.split_at(bytes.len() - 8);
        if checksum(body).to_le_bytes() != tag {
            return Err(InvalidCheckpoint);
        }
        let mut parts = data
            .as_chunks::<8>()
            .0
            .iter()
            .copied()
            .map(u64::from_le_bytes);
        let mut read = || parts.next().ok_or(InvalidCheckpoint);
        let mut p = self.start(read()?);
        for b in &mut p.bins {
            b.available = read()?;
        }
        for (op, job) in p.graph.ops.iter().zip(&mut p.jobs) {
            job.powered = match read()? {
                0 => false,
                1 => true,
                _ => return Err(InvalidCheckpoint),
            };
            job.remaining = u32::try_from(read()?).map_err(|_| InvalidCheckpoint)?;
            job.finished = read()?;
            if job.remaining >= op.ticks || job.finished > p.now / u64::from(op.ticks) {
                return Err(InvalidCheckpoint);
            }
            if job.remaining > 0 {
                let (i, n) = op.output;
                let b = &mut p.bins[i];
                b.reserved = b.reserved.checked_add(n).ok_or(InvalidCheckpoint)?;
            }
        }
        for (b, spec) in p.bins.iter().zip(&p.graph.buffers) {
            if b.available > spec.capacity || b.reserved > spec.capacity - b.available {
                return Err(InvalidCheckpoint);
            }
        }
        Ok(p)
    }
}

impl Plant {
    pub fn checkpoint(&self) -> Vec<u8> {
        let mut out = self.graph.layout();
        number(&mut out, self.now);
        for b in &self.bins {
            number(&mut out, b.available);
        }
        for job in &self.jobs {
            number(&mut out, u64::from(job.powered));
            number(&mut out, u64::from(job.remaining));
            number(&mut out, job.finished);
        }
        let tag = checksum(&out);
        number(&mut out, tag);
        out
    }
}
