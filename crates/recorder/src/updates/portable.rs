//! Updates replace programs that the Windows setup installed. Development
//! builds elsewhere only check for releases.
use std::{path::Path, sync::mpsc::Sender};

use reclip_core::updates::{Install, Release};

use crate::Input;

pub enum Event {}
pub struct Prepared;

impl Prepared {
    pub fn go(self, _: bool) -> std::io::Result<()> {
        Ok(())
    }
}

pub struct Updater;

impl Updater {
    pub fn load(_: &Path) -> Self {
        Self
    }
    pub fn clean(&mut self) {}
    pub fn supported(&self) -> bool {
        false
    }
    pub fn state(&self) -> Install {
        Install::Portable
    }
    pub fn fail(&mut self, _: String) {}
    pub fn start(&mut self, _: Release, _: bool, _: Sender<Input>) {}
    pub fn cancel_automatic(&mut self, _: bool) {}
    pub fn cancel(&mut self) {}
    pub fn handle(&mut self, _: u64, event: Event, _: bool) -> Option<Prepared> {
        match event {}
    }
    pub fn abandoned(&mut self, _: std::io::Error) {}
    pub fn busy(&self) -> bool {
        false
    }
}
