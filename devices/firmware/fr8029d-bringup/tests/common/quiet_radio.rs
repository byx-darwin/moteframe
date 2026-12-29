use ble_controller::{
    Advertisement, Controller, HciController, LinkBackend, LinkEvent, LinkFrame, TxAdmission,
    Version,
};

#[derive(Debug)]
pub(super) struct BenchRadio;

impl LinkBackend for BenchRadio {
    type Error = ();
    fn reset(&mut self) -> Result<(), ()> {
        Ok(())
    }
    fn advertise(&mut self, _: &Advertisement) -> Result<(), ()> {
        Ok(())
    }
    fn stop(&mut self) -> Result<(), ()> {
        Ok(())
    }
    fn poll(&mut self) -> Result<Option<LinkEvent>, ()> {
        Ok(None)
    }
    fn transmit(&mut self, _: u32, _: LinkFrame) -> Result<TxAdmission, ()> {
        Ok(TxAdmission::Busy)
    }
    fn connection_update(&mut self, _: &[u8]) -> Result<(), ()> {
        Ok(())
    }
    fn channel_map(&mut self, _: &[u8]) -> Result<(), ()> {
        Ok(())
    }
}

pub(super) fn controller() -> HciController<BenchRadio> {
    HciController::new(Controller::new(BenchRadio, Version::new(8, 0xffff, 1)))
}
