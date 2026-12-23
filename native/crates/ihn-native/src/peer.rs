//! placeholder
use crate::host::Core;
use ihn_core::codec::Reader;
#[derive(Default)]
pub struct Peers;
impl Core {
    pub(crate) fn peer_effect(&mut self, code: u8, r: &mut Reader) -> Option<()> {
        let engine = self.inbox.engine;
        match code {
            0x65 => self.shared.channels.open_channel(engine, r.str()?),
            0x66 => {
                let name = r.str()?;
                self.shared.channels.send(engine, name, r.bytes()?);
            }
            0x67 => self.shared.channels.close_channel(engine, r.str()?),
            _ => {}
        }
        Some(())
    }
}
