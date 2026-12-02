//! A device retains one manual operation, keyed by authenticated installation and operation number.
use super::{Status, metric_len, valid_value};

/// Product callbacks for a single manual measurement.
pub trait MeasurementDriver {
    /// Start the hardware once. Retain the supplied installation and number for asynchronous results and events. An error leaves the operation unchanged.
    ///
    /// # Errors
    /// Return a product status when the sensor cannot start.
    fn start(
        &mut self,
        installation: [u8; 16],
        metric: u8,
        action: u8,
        id: u32,
    ) -> Result<(), Status>;
    /// Stop the physical operation identified by its metric and number.
    ///
    /// # Errors
    /// Return a product status when the operation cannot be stopped.
    fn stop(&mut self, installation: [u8; 16], metric: u8, id: u32) -> Result<(), Status>;
}
/// Shared retained state and product driver used together for a measurement request.
pub struct MeasurementPort<'a> {
    /// The device-wide retained measurement slot.
    pub state: &'a mut MeasurementState,
    /// Physical measurement engine.
    pub driver: &'a mut dyn MeasurementDriver,
}
struct Operation {
    owner: [u8; 16],
    id: u32,
    metric: u8,
    action: u8,
    status: u8,
    reason: u8,
    result: Option<(u32, [u8; 6])>,
}
#[derive(Default)]
/// Device-wide operation state. Keep across BLE disconnects and discard on device reset.
pub struct MeasurementState {
    current: Option<Operation>,
}
impl MeasurementState {
    /// Accept or stop one manual operation owned by the authenticated installation.
    ///
    /// # Errors
    /// Checks the metric, action, number, owner and active state before calling the driver.
    pub fn control(
        &mut self,
        owner: [u8; 16],
        metric: u8,
        action: u8,
        id: u32,
        driver: &mut dyn MeasurementDriver,
    ) -> Result<(), Status> {
        if id == 0 || metric_len(metric).is_none() || action > 2 {
            return Err(Status::Format);
        }
        if let Some(op) = self.current.as_mut() {
            if (op.owner, op.id) == (owner, id) {
                if op.metric != metric || (action != 0 && op.action != action) {
                    return Err(Status::Conflict);
                }
                if action == 0 && op.status == 1 {
                    driver.stop(owner, metric, id)?;
                    op.status = 4;
                    op.reason = 1;
                }
                return Ok(());
            }
            if action == 0 {
                return Err(Status::NoData);
            }
            if op.status == 1 {
                return Err(Status::Unavailable);
            }
            if op.owner == owner && id < op.id {
                return Err(Status::Conflict);
            }
        }
        if action == 0 {
            return Err(Status::NoData);
        }
        driver.start(owner, metric, action, id)?;
        self.current = Some(Operation {
            owner,
            id,
            metric,
            action,
            status: 1,
            reason: 0,
            result: None,
        });
        Ok(())
    }
    /// Called only for manual measurements by the sensor driver. Automatic readings never replace this slot.
    ///
    /// # Errors
    /// Rejects a different or completed operation and malformed metric bytes.
    pub fn result(
        &mut self,
        owner: [u8; 16],
        id: u32,
        utc: u32,
        value: &[u8],
    ) -> Result<(), Status> {
        let op = self.active(owner, id)?;
        if !valid_value(op.metric, value) {
            return Err(Status::Format);
        }
        let mut bytes = [0; 6];
        bytes[..value.len()].copy_from_slice(value);
        op.result = Some((utc, bytes));
        Ok(())
    }
    /// Record a terminal sensor event (0 success, 1 stopped, 2 unworn or 3 poor signal).
    ///
    /// # Errors
    /// Rejects unknown operations and reasons or a successful end without a reading.
    pub fn end(&mut self, owner: [u8; 16], id: u32, reason: u8) -> Result<(), Status> {
        let op = self.active(owner, id)?;
        op.status = match reason {
            0 if op.result.is_some() => 2,
            0 => return Err(Status::NoData),
            1 => 4,
            2 | 3 => 3,
            _ => return Err(Status::Format),
        };
        op.reason = reason;
        Ok(())
    }
    fn active(&mut self, owner: [u8; 16], id: u32) -> Result<&mut Operation, Status> {
        let op = self
            .current
            .as_mut()
            .filter(|o| o.owner == owner && o.id == id)
            .ok_or(Status::NoData)?;
        if op.status != 1 {
            return Err(Status::Conflict);
        }
        Ok(op)
    }
    /// Current metric and action, or two zero bytes when idle.
    #[must_use]
    pub fn activity(&self) -> [u8; 2] {
        self.current
            .as_ref()
            .filter(|o| o.status == 1)
            .map_or([0, 0], |o| [o.metric, o.action])
    }
    /// Write the last retained state and, on success, its UTC and exact metric bytes.
    ///
    /// # Errors
    /// Returns `NoData` for an unknown installation/number and `Format` for number zero.
    pub fn query(&self, owner: [u8; 16], id: u32, out: &mut [u8; 16]) -> Result<usize, Status> {
        if id == 0 {
            return Err(Status::Format);
        }
        let op = self
            .current
            .as_ref()
            .filter(|o| o.owner == owner && o.id == id)
            .ok_or(Status::NoData)?;
        out[..3].copy_from_slice(&[op.metric, op.status, op.reason]);
        if op.status != 2 {
            return Ok(3);
        }
        let (utc, value) = op.result.ok_or(Status::NoData)?;
        let n = metric_len(op.metric).ok_or(Status::Unavailable)?;
        out[3..7].copy_from_slice(&utc.to_le_bytes());
        out[7..7 + n].copy_from_slice(&value[..n]);
        Ok(7 + n)
    }
}

impl core::fmt::Debug for MeasurementPort<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("MeasurementPort")
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}
impl core::fmt::Debug for MeasurementState {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("MeasurementState")
            .field("occupied", &self.current.is_some())
            .finish_non_exhaustive()
    }
}
