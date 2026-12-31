//! Fully bound component with independent periodic pumps and ordinary
//! engines. A powered tick runs production, burns once per controller,
//! then transfers completed fuel in the caller's deterministic order.
//! The new power state applies to the following tick, including after
//! starvation. Never use this contract for a pump driven by its own sink.
use super::{Circuit, Motor, Pump};
use crate::{
    Pos,
    math::{Error, Plant, Stats},
};

pub struct ClosedCircuit {
    circuit: Circuit,
    pumps: Vec<Pump>,
}

#[derive(Default, Debug)]
pub struct ClosedReport {
    pub stats: Stats,
    pub boundaries: u64,
    pub stops: u64,
    pub starts: u64,
    pub moved: u64,
    pub burned: u64,
}

impl Circuit {
    /// Caller proves fixed rpm while powered, no startup lag or other
    /// tank consumers, and invalidates the graph on external changes.
    pub fn close(self, pumps: Vec<Pump>) -> Result<ClosedCircuit, Error> {
        self.validate_pumps(&pumps)?;
        if self.motors.values().any(|m| m.auxiliary_mb != 0) {
            return Err(Error::InvalidGraph);
        }
        let mut closed = ClosedCircuit {
            circuit: self,
            pumps,
        };
        closed.sync_power()?;
        Ok(closed)
    }
}

impl ClosedCircuit {
    /// Bind a snapshot even when fuel ran out between two pump strokes.
    /// Requires the same guarantees as Circuit::close.
    pub fn compile(
        plant: Plant,
        bindings: &[Option<Pos>],
        motors: std::collections::BTreeMap<Pos, Motor>,
        pumps: Vec<Pump>,
    ) -> Result<Self, Error> {
        Circuit::bind(plant, bindings, motors)
            .ok_or(Error::InvalidGraph)?
            .close(pumps)
    }

    pub fn plant(&self) -> &Plant {
        self.circuit.plant()
    }
    pub fn motor(&self, pos: Pos) -> Option<&Motor> {
        self.circuit.motor(pos)
    }
    pub fn into_parts(self) -> (Plant, std::collections::BTreeMap<Pos, Motor>) {
        self.circuit.into_parts()
    }

    fn sync_power(&mut self) -> Result<(), Error> {
        for (op, binding) in self.circuit.bindings.iter().enumerate() {
            if let Some(pos) = binding {
                let powered = self.circuit.motors[pos].tank.amount != 0;
                self.circuit.plant.set_power(op, powered)?;
            }
        }
        Ok(())
    }

    pub fn advance_to(&mut self, until: u64) -> Result<ClosedReport, Error> {
        if until < self.plant().now() {
            return Err(Error::TimeReversed);
        }
        let mut out = ClosedReport::default();
        let mut due = Vec::with_capacity(self.pumps.len());
        let mut tanks = Vec::with_capacity(self.circuit.motors.len());
        while self.plant().now() < until {
            let now = self.plant().now();
            let mut end = until;
            due.clear();
            for pump in &self.pumps {
                let at = pump.next(&self.circuit, end)?;
                if let Some(t) = at {
                    end = t;
                }
                due.push(at);
            }
            // A dry tank may wait for a producer in another power group.
            // Shorten the interval before committing ANY group.
            tanks.clear();
            for motor in self.circuit.motors.values() {
                let burn = motor.tank.project(end - now).ok_or(Error::InvalidGraph)?;
                if motor.tank.amount > 0 {
                    end = now + burn.elapsed;
                }
                tanks.push((motor.tank.amount, burn));
            }
            for (m, (_, burn)) in self.circuit.motors.values().zip(&mut tanks) {
                if burn.elapsed > end - now {
                    *burn = m.tank.project(end - now).ok_or(Error::InvalidGraph)?;
                }
            }
            let stats = self.circuit.plant.advance_to(end)?;
            out.boundaries += 1;
            out.stats.intervals = out.stats.intervals.saturating_add(stats.intervals);
            out.stats.skipped_ticks = out.stats.skipped_ticks.saturating_add(stats.skipped_ticks);
            for (m, &(before, burn)) in self.circuit.motors.values_mut().zip(&tanks) {
                m.tank = burn.tank;
                out.burned = out.burned.saturating_add(u64::from(before - m.tank.amount));
            }
            for (pump, &at) in self.pumps.iter().zip(&due) {
                if at == Some(end) {
                    let n = self.circuit.transfer(pump.controller, pump.limit)?;
                    out.moved = out.moved.saturating_add(u64::from(n));
                }
            }
            for (m, &(before, _)) in self.circuit.motors.values().zip(&tanks) {
                match (before, m.tank.amount) {
                    (0, 0) => (),
                    (0, _) => out.starts += 1,
                    (_, 0) => out.stops += 1,
                    _ => (),
                }
            }
            self.sync_power()?;
        }
        Ok(out)
    }
}
