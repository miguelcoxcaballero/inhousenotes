//! placeholder
#[derive(Default)]
pub struct Shell;
impl crate::host::Core {
    pub(crate) fn shell_files(&mut self, _data: &[u8]) {}
    pub(crate) fn shell_resized(&mut self) {}
}
