//! Test support: transaction records as the app writes them.

use ihn_app::abi::{fam, kind, Config, Node, OutBuf};
use ihn_app::store::{self, Tx};
use ihn_app::{App, Ask, Host, IntlOp, LsOp, Metric, Rect};
use ihn_core::codec::{Reader, Writer};

#[derive(Default)]
struct Rec(OutBuf);

impl Host for Rec {
    fn out(&mut self) -> &mut OutBuf { &mut self.0 }
    fn flush(&mut self) {}
    fn rect(&mut self, _: Node) -> Rect { Rect::default() }
    fn metric(&mut self, _: Node, _: Metric) -> f64 { 0.0 }
    fn now(&self) -> f64 { 0.0 }
    fn time(&self) -> f64 { 0.0 }
    fn random(&mut self, _: &mut [u8]) {}
    fn ls(&mut self, _: LsOp, _: &str, _: Option<&str>) -> Option<String> { None }
    fn intl(&mut self, _: IntlOp, _: &str) -> String { String::new() }
    fn log(&mut self, _: u32, _: &str) {}
    fn ask(&mut self, _: Ask, _: &str) -> String { String::new() }
}

/// The payload of the `TX` record of `t`: `u32 req, u32 db, u8 flags, u32 n, n × operation`.
pub fn encode(t: Tx) -> Vec<u8> {
    let mut app = App::new(Config::default());
    let mut host = Rec::default();
    store::tx(&mut app, &mut host, 0x2100_0001, t);
    let mut parts = (0, Vec::new());
    for _ in 0..2 {
        let buf = std::mem::take(&mut host.0.w.buf);
        let mut r = Reader::new(&buf);
        while let (Some(family), Some(op), Some(payload)) = (r.u8(), r.u8(), r.bytes()) {
            match (family, op) {
                (fam::FX, 0x20) => {
                    let mut w = Writer::default();
                    w.raw(&payload[..4]);
                    w.i32(0);
                    w.u32(0);
                    app.event(&mut host, kind::IO, &w.buf);
                }
                (fam::FX, 0x26) => {
                    parts.0 += u32::from_le_bytes(payload[..4].try_into().unwrap());
                    parts.1.extend_from_slice(&payload[4..]);
                }
                (fam::FX, 0x22) => {
                    let mut out = payload.to_vec();
                    if parts.0 > 0 {
                        let n = parts.0 + u32::from_le_bytes(out[9..13].try_into().unwrap());
                        out[9..13].copy_from_slice(&n.to_le_bytes());
                        out[8] &= !4;
                        out.splice(13..13, parts.1);
                    }
                    return out;
                }
                _ => {}
            }
        }
    }
    panic!("the store sent no transaction");
}
