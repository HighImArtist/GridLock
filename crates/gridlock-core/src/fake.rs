//! An in-memory [`SystemIo`] for tests and for the UI's simulation mode.
//! Supports injected failures so the engine's undo paths are exercised.

use crate::error::Refusal;
use crate::io::SystemIo;
use crate::target::{Target, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default)]
pub struct FakeIo {
    values: Mutex<HashMap<Target, Value>>,
    denied: Mutex<HashSet<Target>>,
    fail_write: Mutex<HashSet<Target>>,
    ignore_write: Mutex<HashSet<Target>>,
    fail_read: Mutex<HashSet<Target>>,
    writes: AtomicUsize,
}

impl FakeIo {
    pub fn set(&self, t: Target, v: Value) {
        self.values.lock().unwrap().insert(t, v);
    }
    pub fn get(&self, t: &Target) -> Option<Value> {
        self.values.lock().unwrap().get(t).cloned()
    }
    pub fn deny(&self, t: Target) {
        self.denied.lock().unwrap().insert(t);
    }
    pub fn fail_writes_to(&self, t: Target) {
        self.fail_write.lock().unwrap().insert(t);
    }
    /// Writes "succeed" but don't change anything (a driver that ignores us).
    pub fn ignore_writes_to(&self, t: Target) {
        self.ignore_write.lock().unwrap().insert(t);
    }
    pub fn fail_reads_of(&self, t: Target) {
        self.fail_read.lock().unwrap().insert(t);
    }
    /// Successful writes so far.
    pub fn writes(&self) -> usize {
        self.writes.load(Ordering::SeqCst)
    }
}

impl SystemIo for FakeIo {
    fn read(&self, t: &Target) -> Result<Option<Value>, String> {
        if self.fail_read.lock().unwrap().contains(t) {
            return Err("injected read failure".into());
        }
        Ok(self.get(t))
    }
    fn write(&self, t: &Target, v: Option<&Value>) -> Result<(), String> {
        if self.fail_write.lock().unwrap().contains(t) {
            return Err("injected write failure".into());
        }
        self.writes.fetch_add(1, Ordering::SeqCst);
        if self.ignore_write.lock().unwrap().contains(t) {
            return Ok(());
        }
        let mut m = self.values.lock().unwrap();
        match v {
            Some(v) => m.insert(t.clone(), v.clone()),
            None => m.remove(t),
        };
        Ok(())
    }
    fn check(&self, t: &Target) -> Result<(), Refusal> {
        if self.denied.lock().unwrap().contains(t) { Err(Refusal::NotAllowed(t.to_string())) } else { Ok(()) }
    }
    fn is_simulated(&self) -> bool {
        true
    }
}
