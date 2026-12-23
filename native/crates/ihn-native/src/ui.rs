//! placeholder until ihn_ui::Ui lands
use ihn_app::abi::Node;
use ihn_app::{Ask, Metric, Rect};
pub struct Ui;
impl Ui {
    pub fn apply(&mut self, _op: u8, _p: &[u8]) {}
    pub fn canvas_key(&mut self, _n: Node) -> u32 { 0 }
    pub fn rect(&mut self, _n: Node) -> Rect { Rect::default() }
    pub fn metric(&mut self, _n: Node, _m: Metric) -> f64 { 0.0 }
    pub fn ask(&mut self, _q: Ask, _i: &str) -> String { String::new() }
}
