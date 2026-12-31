//! Native VST3 / VST2 / CLAP plugin scanning and hosting (Windows x64).
//!
//! Threading model:
//! - Instances are created, reconfigured and destroyed on control threads (`sync_state`).
//! - The audio thread reaches them through [`PluginRack::try_process_channel`] (or
//!   [`PluginRack::try_process`]), which checks an atomic active count first and uses
//!   `try_lock`: it never blocks, and plugins are bypassed for one block if a control
//!   operation briefly holds the rack.
//! - Editors run on one dedicated STA GUI thread ([`editor_window`]); an editor is always
//!   closed before its instance is dropped.

#[cfg(not(target_family = "wasm"))]
use ::libloading;

/// A browser cannot load plugin files, so every plugin reports that instead.
#[cfg(target_family = "wasm")]
mod libloading {
    pub struct Library;
    impl Library {
        pub unsafe fn new(_: &std::path::Path) -> Result<Self, &'static str> {
            Err("plugins only load in the Windows app")
        }
        pub unsafe fn get<T>(&self, _: &[u8]) -> Result<Box<T>, &'static str> {
            Err("plugins only load in the Windows app")
        }
    }
}

pub mod clap;
pub mod editor_window;
pub mod scanner;
pub mod vst2;
pub mod vst3;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use parking_lot::{Mutex, MutexGuard};
use tracing::warn;
use uuid::Uuid;

use crate::domain::models::{
    ChannelId, MixerState, PluginDescriptor, PluginFormat, PluginParamValue, PluginSlotState,
};
use crate::dsp::sanitize_sample;
use crate::error::{AudTatoError, Result};

pub use scanner::{default_scan_dirs, scan_plugins};

/// A live, activated plugin. `process` runs on the audio thread; everything else at control rate.
pub trait PluginInstance: Send {
    fn name(&self) -> &str;
    /// Processes a stereo block in place (`len <= max_block`). Output is finite.
    fn process(&mut self, left: &mut [f32], right: &mut [f32]);
    /// Re-activates the plugin for a new sample rate / maximum block size.
    fn set_format(&mut self, sample_rate: u32, max_block: u32) -> Result<()>;
    /// Current parameter list with normalized values (`id` is the parameter index).
    fn parameters(&mut self) -> Vec<PluginParamValue>;
    fn set_parameter(&mut self, index: u32, normalized: f32);
    /// Editor handle for the GUI thread, `None` when the plugin has no editor.
    fn editor(&mut self) -> Option<Box<dyn PluginEditor>>;
    /// Returns whether the plugin instance is currently active.
    fn is_active(&self) -> bool {
        true
    }
    /// Deactivates a bypassed plugin so internal worker/metering threads go idle (idempotent).
    /// Never called concurrently with `process`.
    fn deactivate(&mut self) {}
    /// Re-activates a deactivated plugin for `(sample_rate, max_block)` (idempotent).
    fn activate(&mut self, _sample_rate: u32, _max_block: u32) -> Result<()> {
        Ok(())
    }
}

/// Plugin GUI handle; every method is called on the editor GUI thread.
pub trait PluginEditor: Send {
    /// Preferred client size in pixels.
    fn size(&mut self) -> Option<(i32, i32)>;
    /// Embeds the editor into `parent` (a Win32 `HWND`).
    fn open(&mut self, parent: isize) -> bool;
    /// Periodic idle (30 ms timer while open).
    fn idle(&mut self) {}
    fn close(&mut self);
}

/// Replaces NaN/Inf/subnormal plugin output with silence and clamps to +/-4.0 (+12 dBFS),
/// so a misbehaving plugin can never blast the downstream buses.
pub(crate) fn sanitize_block(buf: &mut [f32]) {
    for s in buf {
        *s = sanitize_sample(*s).clamp(-4.0, 4.0);
    }
}

/// Loads and activates a plugin binary.
pub fn load_plugin(
    format: PluginFormat,
    path: &str,
    plugin_id: &str,
    sample_rate: u32,
    max_block: u32,
) -> Result<Box<dyn PluginInstance>> {
    match format {
        PluginFormat::Vst3 => Ok(Box::new(vst3::Vst3Plugin::load(
            path,
            plugin_id,
            sample_rate,
            max_block,
        )?)),
        PluginFormat::Vst2 => Ok(Box::new(vst2::Vst2Plugin::load(
            path,
            sample_rate,
            max_block,
        )?)),
        PluginFormat::Clap => Ok(Box::new(clap::ClapPlugin::load(
            path,
            plugin_id,
            sample_rate,
            max_block,
        )?)),
    }
}

pub(crate) fn plugin_error(path: &str, msg: impl std::fmt::Display) -> AudTatoError {
    AudTatoError::AudioBackend(format!("plugin {path}: {msg}"))
}

struct RackEntry {
    channel_id: ChannelId,
    slot: PluginSlotState,
    enabled: Arc<AtomicBool>,
    instance: Box<dyn PluginInstance>,
}

/// Live plugin instances shared between the control side and the audio thread.
#[derive(Default)]
pub struct PluginRack {
    entries: Mutex<Vec<RackEntry>>,
    max_block: AtomicUsize,
    active_count: AtomicUsize,
}

/// Audio-thread view of the rack for one block.
pub struct RackGuard<'a> {
    entries: MutexGuard<'a, Vec<RackEntry>>,
    max_block: usize,
}

fn process_channel_entries(
    entries: &mut [RackEntry],
    max_block: usize,
    channel_id: ChannelId,
    left: &mut [f32],
    right: &mut [f32],
) {
    let n = left.len().min(right.len());
    for entry in entries
        .iter_mut()
        .filter(|e| e.channel_id == channel_id && e.enabled.load(Ordering::Acquire))
    {
        let mut start = 0;
        while start < n {
            let end = (start + max_block).min(n);
            entry
                .instance
                .process(&mut left[start..end], &mut right[start..end]);
            start = end;
        }
    }
}

impl PluginRack {
    /// Lock-free check: `true` when at least one loaded plugin slot is enabled.
    #[inline]
    pub fn has_active_plugins(&self) -> bool {
        self.active_count.load(Ordering::Acquire) > 0
    }

    /// Non-blocking: `None` when inactive/empty or when a control operation holds the rack.
    pub fn try_process(&self) -> Option<RackGuard<'_>> {
        if !self.has_active_plugins() {
            return None;
        }
        let entries = self.entries.try_lock()?;
        if entries.is_empty() {
            return None;
        }
        let max_block = self.max_block.load(Ordering::Relaxed).max(1);
        Some(RackGuard { entries, max_block })
    }

    /// Lock-free bypass when no plugins are enabled; otherwise acquires `try_lock` strictly
    /// around `channel_id`'s enabled slots (never blocks the audio thread).
    pub fn try_process_channel(&self, channel_id: ChannelId, left: &mut [f32], right: &mut [f32]) {
        if !self.has_active_plugins() {
            return;
        }
        let Some(mut entries) = self.entries.try_lock() else {
            return;
        };
        let max_block = self.max_block.load(Ordering::Relaxed).max(1);
        process_channel_entries(&mut entries, max_block, channel_id, left, right);
    }

    pub fn len(&self) -> usize {
        self.entries.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl RackGuard<'_> {
    /// Runs `channel_id`'s enabled slots in chain order (chunked to `max_block`).
    pub fn process(&mut self, channel_id: ChannelId, left: &mut [f32], right: &mut [f32]) {
        process_channel_entries(&mut self.entries, self.max_block, channel_id, left, right);
    }
}

struct TrackedEditor {
    inner: Box<dyn PluginEditor>,
    slot_id: Uuid,
    open_editors: Arc<Mutex<HashSet<Uuid>>>,
    registered: bool,
}

impl TrackedEditor {
    fn unregister(&mut self) {
        if self.registered {
            self.open_editors.lock().remove(&self.slot_id);
            self.registered = false;
        }
    }
}

impl PluginEditor for TrackedEditor {
    fn size(&mut self) -> Option<(i32, i32)> {
        self.inner.size()
    }

    fn open(&mut self, parent: isize) -> bool {
        let opened = self.inner.open(parent);
        if opened && !self.registered {
            self.open_editors.lock().insert(self.slot_id);
            self.registered = true;
        }
        opened
    }

    fn idle(&mut self) {
        self.inner.idle();
    }

    fn close(&mut self) {
        self.inner.close();
        self.unregister();
    }
}

impl Drop for TrackedEditor {
    fn drop(&mut self) {
        self.unregister();
    }
}

struct AppliedSlot {
    channel_id: ChannelId,
    slot: PluginSlotState,
    /// Shared with the live `RackEntry` when loaded; `None` for unloaded bypassed/skipped slots.
    enabled: Option<Arc<AtomicBool>>,
    /// Mirrors `entry.instance.is_active()` so bypass deactivation/reactivation never drifts.
    active: bool,
}

fn slots_exact_match(state: &MixerState, applied: &[AppliedSlot]) -> bool {
    let mut iter = applied.iter();
    for ch in &state.channels {
        for slot in &ch.plugins {
            match iter.next() {
                Some(a) if a.channel_id == ch.id && a.slot == *slot => {}
                _ => return false,
            }
        }
    }
    iter.next().is_none()
}

fn slot_matches_except_enabled(a: &PluginSlotState, b: &PluginSlotState) -> bool {
    let PluginSlotState {
        slot_id,
        plugin_id,
        name,
        format,
        path,
        enabled: _,
        parameters,
    } = a;
    *slot_id == b.slot_id
        && *plugin_id == b.plugin_id
        && *name == b.name
        && *format == b.format
        && *path == b.path
        && *parameters == b.parameters
}

/// True when only `enabled` flags changed and every transition can run atomically
/// without loading, activating, or deactivating any plugin instance.
fn can_toggle_atomically(
    state: &MixerState,
    applied: &[AppliedSlot],
    mut is_editor_open: impl FnMut(Uuid) -> bool,
) -> bool {
    let mut iter = applied.iter();
    for ch in &state.channels {
        for slot in &ch.plugins {
            match iter.next() {
                Some(a)
                    if a.channel_id == ch.id
                        && slot_matches_except_enabled(&a.slot, slot)
                        && if slot.enabled {
                            a.enabled.is_some() && a.active
                        } else {
                            a.enabled.is_none() || !a.active || is_editor_open(slot.slot_id)
                        } => {}
                _ => return false,
            }
        }
    }
    iter.next().is_none()
}

/// Owns the plugin rack, reconciles it with `MixerState`, and drives editor windows.
pub struct PluginHostManager {
    rack: Arc<PluginRack>,
    format: Mutex<(u32, u32)>,
    /// Last applied slots plus their atomic bypass flags; avoids allocations and rack locking on fast paths.
    applied: Mutex<Vec<AppliedSlot>>,
    open_editors: Arc<Mutex<HashSet<Uuid>>>,
    editors: OnceLock<std::result::Result<editor_window::EditorThread, String>>,
}

impl PluginHostManager {
    pub fn new(sample_rate: u32, max_block: u32) -> Self {
        let rack = Arc::new(PluginRack::default());
        rack.max_block
            .store(max_block.max(1) as usize, Ordering::Relaxed);
        Self {
            rack,
            format: Mutex::new((sample_rate.max(1), max_block.max(1))),
            applied: Mutex::new(Vec::new()),
            open_editors: Arc::new(Mutex::new(HashSet::new())),
            editors: OnceLock::new(),
        }
    }

    fn is_editor_open(&self, slot_id: Uuid) -> bool {
        self.open_editors.lock().contains(&slot_id)
    }

    fn run_lifecycle<T: Send + 'static>(
        &self,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T> {
        if let Some(Ok(gui)) = self.editors.get() {
            gui.run_on_gui(f)
        } else {
            Ok(f())
        }
    }

    /// Shared rack for `AudioMixerEngine::attach_plugin_rack`.
    pub fn rack(&self) -> Arc<PluginRack> {
        Arc::clone(&self.rack)
    }

    /// Scans default folders plus `extra_dirs` (see [`scanner::scan_plugins`]).
    pub fn scan_plugins(extra_dirs: &[String]) -> Vec<PluginDescriptor> {
        scan_plugins(extra_dirs)
    }

    pub fn instance_count(&self) -> usize {
        self.rack.len()
    }

    /// Loads new enabled slots, drops removed ones and applies enable/param/order changes.
    /// Zero allocations when plugin slots are unchanged; zero rack-lock contention when only
    /// `enabled` flags toggle on loaded instances. On error nothing is modified.
    pub fn sync_state(&self, state: &MixerState) -> Result<()> {
        self.sync_state_inner(state, false).map(|_| ())
    }

    /// Like [`Self::sync_state`], but loads each slot independently so one failing plugin
    /// logs a warning and is skipped instead of aborting the rest of the mixer restore.
    /// Returns `(channel_id, slot_id, error)` for any slot that failed to load.
    pub fn sync_state_resilient(&self, state: &MixerState) -> Vec<(ChannelId, Uuid, String)> {
        self.sync_state_inner(state, true).unwrap_or_default()
    }

    fn sync_state_inner(
        &self,
        state: &MixerState,
        resilient: bool,
    ) -> Result<Vec<(ChannelId, Uuid, String)>> {
        let mut applied = self.applied.lock();
        let has_active_bypassed = applied
            .iter()
            .any(|a| a.enabled.is_some() && !a.slot.enabled && a.active);
        let has_closed_bypassed = has_active_bypassed
            && applied.iter().any(|a| {
                a.enabled.is_some()
                    && !a.slot.enabled
                    && a.active
                    && !self.is_editor_open(a.slot.slot_id)
            });
        if slots_exact_match(state, &applied) && !has_closed_bypassed {
            return Ok(Vec::new());
        }
        if can_toggle_atomically(state, &applied, |id| self.is_editor_open(id)) {
            let mut active = 0usize;
            let mut idx = 0usize;
            for ch in &state.channels {
                for slot in &ch.plugins {
                    let entry = &mut applied[idx];
                    entry.slot.enabled = slot.enabled;
                    if let Some(flag) = &entry.enabled {
                        flag.store(slot.enabled, Ordering::Release);
                        if slot.enabled {
                            active += 1;
                        }
                    }
                    idx += 1;
                }
            }
            self.rack.active_count.store(active, Ordering::Release);
            return Ok(Vec::new());
        }

        let desired: Vec<(ChannelId, PluginSlotState)> = state
            .channels
            .iter()
            .flat_map(|ch| ch.plugins.iter().map(move |s| (ch.id, s.clone())))
            .collect();
        let (sr, block) = *self.format.lock();

        let loaded_ids: Vec<Uuid> = applied
            .iter()
            .filter(|a| a.enabled.is_some())
            .map(|a| a.slot.slot_id)
            .collect();
        let mut fresh = Vec::new();
        let mut failures = Vec::new();
        for (channel_id, slot) in desired
            .iter()
            .filter(|(_, s)| s.enabled && !loaded_ids.contains(&s.slot_id))
        {
            // Load on the dedicated STA plugin GUI thread so JUCE / VST3 / VST2 plugins
            // register their message manager and COM objects on the exact thread that hosts editors.
            let fmt = slot.format;
            let path = slot.path.clone();
            let plugin_id = slot.plugin_id.clone();
            let params = slot.parameters.clone();
            let load_res = match self.editor_thread() {
                Ok(gui) => match gui.run_on_gui(move || {
                    let mut instance = load_plugin(fmt, &path, &plugin_id, sr, block)?;
                    for p in &params {
                        instance.set_parameter(p.id, p.normalized);
                    }
                    Ok(instance)
                }) {
                    Ok(inner) => inner,
                    Err(err) => Err(err),
                },
                Err(err) => Err(err),
            };
            match load_res {
                Ok(instance) => {
                    fresh.push(RackEntry {
                        channel_id: *channel_id,
                        slot: slot.clone(),
                        enabled: Arc::new(AtomicBool::new(slot.enabled)),
                        instance,
                    });
                }
                Err(err) if resilient => {
                    warn!(
                        channel_id = %channel_id,
                        slot_id = %slot.slot_id,
                        plugin = %slot.name,
                        path = %slot.path,
                        "skipping failing plugin slot during restore: {err}"
                    );
                    failures.push((*channel_id, slot.slot_id, err.to_string()));
                }
                Err(err) => return Err(err),
            }
        }

        let open_snapshot: HashSet<Uuid> = self.open_editors.lock().clone();
        let mut to_deactivate: Vec<RackEntry> = Vec::new();
        let mut to_activate: Vec<(RackEntry, PluginSlotState)> = Vec::new();
        let removed: Vec<RackEntry> = {
            let mut entries = self.rack.entries.lock();
            let mut pool: Vec<RackEntry> = entries.drain(..).chain(fresh).collect();
            let mut active = 0usize;
            for (channel_id, slot) in &desired {
                if let Some(pos) = pool.iter().position(|e| e.slot.slot_id == slot.slot_id) {
                    let mut e = pool.swap_remove(pos);
                    e.channel_id = *channel_id;
                    let currently_active = e.instance.is_active();
                    if slot.enabled && !currently_active {
                        e.enabled.store(false, Ordering::Release);
                        to_activate.push((e, slot.clone()));
                    } else if !slot.enabled
                        && currently_active
                        && !open_snapshot.contains(&slot.slot_id)
                    {
                        for p in &slot.parameters {
                            let old = e.slot.parameters.iter().find(|o| o.id == p.id);
                            if old.map(|o| o.normalized) != Some(p.normalized) {
                                e.instance.set_parameter(p.id, p.normalized);
                            }
                        }
                        e.enabled.store(false, Ordering::Release);
                        e.slot = slot.clone();
                        to_deactivate.push(e);
                    } else {
                        for p in &slot.parameters {
                            let old = e.slot.parameters.iter().find(|o| o.id == p.id);
                            if old.map(|o| o.normalized) != Some(p.normalized) {
                                e.instance.set_parameter(p.id, p.normalized);
                            }
                        }
                        let run = slot.enabled && currently_active;
                        e.enabled.store(run, Ordering::Release);
                        e.slot = slot.clone();
                        if run {
                            active += 1;
                        }
                        entries.push(e);
                    }
                }
            }
            self.rack.active_count.store(active, Ordering::Release);
            pool
        };

        for e in &removed {
            let _ = self.close_plugin_editor(e.slot.slot_id);
        }

        let mut lifecycle_err: Option<AudTatoError> = None;
        let (deactivated, activated, activate_failures) =
            if !to_deactivate.is_empty() || !to_activate.is_empty() || !removed.is_empty() {
                self.run_lifecycle(move || {
                    for e in &mut to_deactivate {
                        e.instance.deactivate();
                    }
                    let mut activated = Vec::with_capacity(to_activate.len());
                    let mut act_failures = Vec::new();
                    for (mut e, desired_slot) in to_activate {
                        match e.instance.activate(sr, block) {
                            Ok(()) => {
                                for p in &desired_slot.parameters {
                                    let old = e.slot.parameters.iter().find(|o| o.id == p.id);
                                    if old.map(|o| o.normalized) != Some(p.normalized) {
                                        e.instance.set_parameter(p.id, p.normalized);
                                    }
                                }
                                e.enabled.store(true, Ordering::Release);
                                e.slot = desired_slot;
                            }
                            Err(err) => {
                                e.enabled.store(false, Ordering::Release);
                                e.slot = desired_slot;
                                act_failures.push((
                                    e.channel_id,
                                    e.slot.slot_id,
                                    e.slot.name.clone(),
                                    err,
                                ));
                            }
                        }
                        activated.push(e);
                    }
                    drop(removed);
                    (to_deactivate, activated, act_failures)
                })?
            } else {
                (Vec::new(), Vec::new(), Vec::new())
            };

        for (ch_id, slot_id, name, err) in activate_failures {
            if resilient {
                warn!(
                    channel_id = %ch_id,
                    slot_id = %slot_id,
                    plugin = %name,
                    "skipping plugin slot that failed to re-activate: {err}"
                );
                failures.push((ch_id, slot_id, err.to_string()));
            } else if lifecycle_err.is_none() {
                lifecycle_err = Some(err);
            }
        }

        let mut next_applied = Vec::with_capacity(desired.len());
        {
            let mut entries = self.rack.entries.lock();
            entries.extend(deactivated);
            entries.extend(activated);
            entries.sort_by_key(|e| {
                desired
                    .iter()
                    .position(|(_, s)| s.slot_id == e.slot.slot_id)
                    .unwrap_or(usize::MAX)
            });
            let mut active = 0usize;
            for (channel_id, slot) in &desired {
                if let Some(e) = entries.iter().find(|e| e.slot.slot_id == slot.slot_id) {
                    let is_active = e.instance.is_active();
                    if e.enabled.load(Ordering::Acquire) && is_active {
                        active += 1;
                    }
                    next_applied.push(AppliedSlot {
                        channel_id: *channel_id,
                        slot: slot.clone(),
                        enabled: Some(Arc::clone(&e.enabled)),
                        active: is_active,
                    });
                } else {
                    next_applied.push(AppliedSlot {
                        channel_id: *channel_id,
                        slot: slot.clone(),
                        enabled: None,
                        active: false,
                    });
                }
            }
            self.rack.active_count.store(active, Ordering::Release);
        }
        *applied = next_applied;
        if let Some(err) = lifecycle_err {
            return Err(err);
        }
        Ok(failures)
    }

    /// Re-activates every currently active instance for a new engine format (control rate).
    /// Deactivated bypassed slots stay inactive and pick up the new format when re-enabled.
    pub fn set_format(&self, sample_rate: u32, max_block: u32) -> Result<()> {
        let fmt = (sample_rate.max(1), max_block.max(1));
        *self.format.lock() = fmt;
        self.rack.max_block.store(fmt.1 as usize, Ordering::Relaxed);
        let mut parked: Vec<RackEntry> = {
            let mut entries = self.rack.entries.lock();
            if entries.is_empty() {
                return Ok(());
            }
            self.rack.active_count.store(0, Ordering::Release);
            std::mem::take(&mut *entries)
        };
        let (sr, blk) = fmt;
        let (reconfigured, outcome) = self.run_lifecycle(move || {
            let mut res = Ok(());
            for e in &mut parked {
                if !e.instance.is_active() {
                    continue;
                }
                if let Err(err) = e.instance.set_format(sr, blk) {
                    res = Err(err);
                    break;
                }
            }
            (parked, res)
        })?;
        let active = reconfigured
            .iter()
            .filter(|e| e.enabled.load(Ordering::Acquire) && e.instance.is_active())
            .count();
        *self.rack.entries.lock() = reconfigured;
        self.rack.active_count.store(active, Ordering::Release);
        outcome
    }

    /// Current parameter values of a live slot.
    pub fn slot_parameters(&self, slot_id: Uuid) -> Option<Vec<PluginParamValue>> {
        let mut entries = self.rack.entries.lock();
        entries
            .iter_mut()
            .find(|e| e.slot.slot_id == slot_id)
            .map(|e| e.instance.parameters())
    }

    fn editor_thread(&self) -> Result<&editor_window::EditorThread> {
        self.editors
            .get_or_init(editor_window::EditorThread::spawn)
            .as_ref()
            .map_err(|e| AudTatoError::AudioBackend(format!("plugin editor thread: {e}")))
    }

    /// Opens (or focuses) the slot's native editor window titled `AudTato — <name>`.
    /// Re-activates a bypassed deactivated slot while keeping audio bypassed so GUI edits work.
    pub fn open_plugin_editor(&self, channel_id: ChannelId, slot_id: Uuid) -> Result<()> {
        let (title, editor) = {
            let mut applied = self.applied.lock();
            let inactive_entry = {
                let mut entries = self.rack.entries.lock();
                let pos = entries
                    .iter()
                    .position(|e| e.channel_id == channel_id && e.slot.slot_id == slot_id)
                    .ok_or_else(|| AudTatoError::not_found("plugin slot", slot_id.to_string()))?;
                if !entries[pos].instance.is_active() {
                    Some((pos, entries.remove(pos)))
                } else {
                    None
                }
            };
            if let Some((pos, mut entry)) = inactive_entry {
                let (sr, block) = *self.format.lock();
                let (entry, res) = self.run_lifecycle(move || {
                    let res = entry.instance.activate(sr, block);
                    (entry, res)
                })?;
                let is_active = entry.instance.is_active();
                {
                    let mut entries = self.rack.entries.lock();
                    let idx = pos.min(entries.len());
                    entries.insert(idx, entry);
                }
                if let Some(a) = applied.iter_mut().find(|a| a.slot.slot_id == slot_id) {
                    a.active = is_active;
                }
                res?;
            }

            let mut entries = self.rack.entries.lock();
            let entry = entries
                .iter_mut()
                .find(|e| e.channel_id == channel_id && e.slot.slot_id == slot_id)
                .ok_or_else(|| AudTatoError::not_found("plugin slot", slot_id.to_string()))?;
            let inner = entry
                .instance
                .editor()
                .ok_or_else(|| AudTatoError::validation("plugin", "this plugin has no editor"))?;
            let editor: Box<dyn PluginEditor> = Box::new(TrackedEditor {
                inner,
                slot_id,
                open_editors: Arc::clone(&self.open_editors),
                registered: false,
            });
            (format!("AudTato \u{2014} {}", entry.slot.name), editor)
        };
        self.editor_thread()?.open(slot_id, title, editor)
    }

    /// Closes the slot's editor window if open (blocks until the GUI thread confirms).
    pub fn close_plugin_editor(&self, slot_id: Uuid) -> Result<()> {
        if let Some(Ok(thread)) = self.editors.get() {
            thread.close(slot_id);
        }
        Ok(())
    }
}

impl Drop for PluginHostManager {
    fn drop(&mut self) {
        let entries: Vec<RackEntry> = {
            self.rack.active_count.store(0, Ordering::Release);
            std::mem::take(&mut *self.rack.entries.lock())
        };
        for e in &entries {
            let _ = self.close_plugin_editor(e.slot.slot_id);
        }
        if !entries.is_empty() {
            if let Some(Ok(gui)) = self.editors.get() {
                let _ = gui.run_on_gui(move || drop(entries));
            }
        }
    }
}

/// Reads a NUL-terminated C string from a fixed buffer.
pub(crate) fn c_buf_to_string(buf: &[u8]) -> String {
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).trim().to_string()
}

/// Reads a NUL-terminated UTF-16 string from a fixed buffer.
pub(crate) fn utf16_buf_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end]).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct GainPlugin(f32);

    impl PluginInstance for GainPlugin {
        fn name(&self) -> &str {
            "Gain"
        }
        fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
            for s in left.iter_mut().chain(right.iter_mut()) {
                *s *= self.0;
            }
        }
        fn set_format(&mut self, _sample_rate: u32, _max_block: u32) -> Result<()> {
            Ok(())
        }
        fn parameters(&mut self) -> Vec<PluginParamValue> {
            Vec::new()
        }
        fn set_parameter(&mut self, _index: u32, _normalized: f32) {}
        fn editor(&mut self) -> Option<Box<dyn PluginEditor>> {
            None
        }
    }

    fn slot(name: &str, path: &str, enabled: bool) -> PluginSlotState {
        PluginSlotState {
            slot_id: Uuid::new_v4(),
            plugin_id: format!("vst3:{name}"),
            name: name.into(),
            format: PluginFormat::Vst3,
            path: path.into(),
            enabled,
            parameters: Vec::new(),
        }
    }

    #[test]
    fn atomic_toggle_and_unchanged_sync_avoid_rack_lock_contention() {
        let host = PluginHostManager::new(48_000, 256);
        let mut state = MixerState::default_studio();
        let ch_id = state.channels[0].id;
        let other_id = state.channels[1].id;
        let s = slot("Gain", "synthetic://gain", true);
        let flag = Arc::new(AtomicBool::new(true));

        host.rack.entries.lock().push(RackEntry {
            channel_id: ch_id,
            slot: s.clone(),
            enabled: Arc::clone(&flag),
            instance: Box::new(GainPlugin(0.5)),
        });
        host.rack.active_count.store(1, Ordering::Release);
        host.applied.lock().push(AppliedSlot {
            channel_id: ch_id,
            slot: s.clone(),
            enabled: Some(Arc::clone(&flag)),
            active: true,
        });
        state.channels[0].plugins.push(s);

        assert!(host.rack.has_active_plugins());
        let (mut l, mut r) = ([1.0f32; 4], [1.0f32; 4]);
        host.rack.try_process_channel(other_id, &mut l, &mut r);
        assert_eq!(l, [1.0; 4]);
        host.rack.try_process_channel(ch_id, &mut l, &mut r);
        assert_eq!(l, [0.5; 4]);

        // Hold the rack mutex on this thread: unchanged sync and atomic toggle while editor
        // is open must complete without locking `rack.entries` (otherwise this would deadlock).
        host.open_editors
            .lock()
            .insert(state.channels[0].plugins[0].slot_id);
        let _audio_lock = host.rack.entries.lock();
        state.channels[0].monitor_gain_db = -3.0;
        host.sync_state(&state).expect("unchanged fast path");

        state.channels[0].plugins[0].enabled = false;
        host.sync_state(&state).expect("atomic disable fast path");
        assert!(!flag.load(Ordering::Acquire));
        assert!(!host.rack.has_active_plugins());

        // With active_count == 0, `try_process_channel` is completely lock-free too.
        let (mut l2, mut r2) = ([1.0f32; 4], [1.0f32; 4]);
        host.rack.try_process_channel(ch_id, &mut l2, &mut r2);
        assert_eq!(l2, [1.0; 4]);

        state.channels[0].plugins[0].enabled = true;
        host.sync_state(&state).expect("atomic re-enable fast path");
        assert!(flag.load(Ordering::Acquire));
        assert!(host.rack.has_active_plugins());
    }

    #[test]
    fn bypass_deactivates_and_reenable_reactivates_preserving_order_and_params() {
        use std::sync::atomic::AtomicUsize;

        struct LifecyclePlugin {
            active: bool,
            activations: Arc<AtomicUsize>,
            deactivations: Arc<AtomicUsize>,
            gain: f32,
        }

        impl PluginInstance for LifecyclePlugin {
            fn name(&self) -> &str {
                "Lifecycle"
            }
            fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
                if !self.active {
                    return;
                }
                for s in left.iter_mut().chain(right.iter_mut()) {
                    *s *= self.gain;
                }
            }
            fn set_format(&mut self, _sample_rate: u32, _max_block: u32) -> Result<()> {
                Ok(())
            }
            fn parameters(&mut self) -> Vec<PluginParamValue> {
                vec![PluginParamValue {
                    id: 0,
                    name: "Gain".into(),
                    normalized: self.gain,
                }]
            }
            fn set_parameter(&mut self, _index: u32, normalized: f32) {
                self.gain = normalized;
            }
            fn editor(&mut self) -> Option<Box<dyn PluginEditor>> {
                None
            }
            fn is_active(&self) -> bool {
                self.active
            }
            fn deactivate(&mut self) {
                if self.active {
                    self.active = false;
                    self.deactivations.fetch_add(1, Ordering::Relaxed);
                }
            }
            fn activate(&mut self, _sample_rate: u32, _max_block: u32) -> Result<()> {
                if !self.active {
                    self.active = true;
                    self.activations.fetch_add(1, Ordering::Relaxed);
                }
                Ok(())
            }
        }

        let host = PluginHostManager::new(48_000, 256);
        let mut state = MixerState::default_studio();
        let ch_id = state.channels[0].id;
        let act_a = Arc::new(AtomicUsize::new(0));
        let deact_a = Arc::new(AtomicUsize::new(0));
        let s_a = slot("A", "synthetic://a", true);
        let s_b = slot("B", "synthetic://b", true);
        let flag_a = Arc::new(AtomicBool::new(true));
        let flag_b = Arc::new(AtomicBool::new(true));

        {
            let mut entries = host.rack.entries.lock();
            entries.push(RackEntry {
                channel_id: ch_id,
                slot: s_a.clone(),
                enabled: Arc::clone(&flag_a),
                instance: Box::new(LifecyclePlugin {
                    active: true,
                    activations: Arc::clone(&act_a),
                    deactivations: Arc::clone(&deact_a),
                    gain: 0.75,
                }),
            });
            entries.push(RackEntry {
                channel_id: ch_id,
                slot: s_b.clone(),
                enabled: Arc::clone(&flag_b),
                instance: Box::new(GainPlugin(1.0)),
            });
        }
        host.rack.active_count.store(2, Ordering::Release);
        {
            let mut applied = host.applied.lock();
            applied.push(AppliedSlot {
                channel_id: ch_id,
                slot: s_a.clone(),
                enabled: Some(Arc::clone(&flag_a)),
                active: true,
            });
            applied.push(AppliedSlot {
                channel_id: ch_id,
                slot: s_b.clone(),
                enabled: Some(Arc::clone(&flag_b)),
                active: true,
            });
        }
        state.channels[0].plugins.push(s_a.clone());
        state.channels[0].plugins.push(s_b.clone());

        // Bypass slot A while editor is closed -> must deactivate A without affecting B.
        state.channels[0].plugins[0].enabled = false;
        host.sync_state(&state).expect("deactivate A");
        assert_eq!(deact_a.load(Ordering::Relaxed), 1);
        assert_eq!(act_a.load(Ordering::Relaxed), 0);
        assert!(!flag_a.load(Ordering::Acquire));
        assert!(flag_b.load(Ordering::Acquire));
        assert!(!host.applied.lock()[0].active);
        assert_eq!(host.rack.active_count.load(Ordering::Acquire), 1);

        // Format change leaves deactivated slot A inactive.
        host.set_format(44_100, 512).expect("set_format");
        assert_eq!(act_a.load(Ordering::Relaxed), 0);
        assert!(!host.rack.entries.lock()[0].instance.is_active());

        // Re-enable slot A -> must re-activate A, keep chain order [A, B], and preserve gain.
        state.channels[0].plugins[0].enabled = true;
        host.sync_state(&state).expect("reactivate A");
        assert_eq!(act_a.load(Ordering::Relaxed), 1);
        assert!(flag_a.load(Ordering::Acquire));
        assert!(host.applied.lock()[0].active);
        assert_eq!(host.rack.active_count.load(Ordering::Acquire), 2);
        let order: Vec<Uuid> = host
            .rack
            .entries
            .lock()
            .iter()
            .map(|e| e.slot.slot_id)
            .collect();
        assert_eq!(order, vec![s_a.slot_id, s_b.slot_id]);
        let (mut l, mut r) = ([1.0f32; 4], [1.0f32; 4]);
        host.rack.try_process_channel(ch_id, &mut l, &mut r);
        assert_eq!(l, [0.75; 4]);

        // Bypass while editor is open -> keeps A active; closing editor triggers deactivation on sync.
        host.open_editors.lock().insert(s_a.slot_id);
        state.channels[0].plugins[0].enabled = false;
        host.sync_state(&state).expect("bypass with editor open");
        assert_eq!(deact_a.load(Ordering::Relaxed), 1);
        assert!(host.applied.lock()[0].active);

        host.open_editors.lock().remove(&s_a.slot_id);
        host.sync_state(&state)
            .expect("deferred deactivate after editor close");
        assert_eq!(deact_a.load(Ordering::Relaxed), 2);
        assert!(!host.applied.lock()[0].active);
    }

    #[test]
    fn tracked_editor_handles_duplicate_open_without_clearing_state() {
        struct DummyEditor;
        impl PluginEditor for DummyEditor {
            fn size(&mut self) -> Option<(i32, i32)> {
                Some((100, 100))
            }
            fn open(&mut self, _parent: isize) -> bool {
                true
            }
            fn close(&mut self) {}
        }

        let open_editors = Arc::new(Mutex::new(HashSet::new()));
        let slot_id = Uuid::new_v4();
        let mut first = TrackedEditor {
            inner: Box::new(DummyEditor),
            slot_id,
            open_editors: Arc::clone(&open_editors),
            registered: false,
        };
        assert!(first.open(1));
        assert!(open_editors.lock().contains(&slot_id));

        // Dropping an unopened duplicate (focus existing window path) must not unregister `slot_id`.
        let second = TrackedEditor {
            inner: Box::new(DummyEditor),
            slot_id,
            open_editors: Arc::clone(&open_editors),
            registered: false,
        };
        drop(second);
        assert!(open_editors.lock().contains(&slot_id));

        first.close();
        assert!(!open_editors.lock().contains(&slot_id));
    }

    #[test]
    fn disabled_unloaded_slots_skip_dll_load_and_resilient_sync_skips_bad_slots() {
        let host = PluginHostManager::new(48_000, 256);
        let mut state = MixerState::default_studio();
        // Safe-Mode bypassed slot must not touch the missing binary.
        state.channels[0]
            .plugins
            .push(slot("SafeBypass", "Z:/missing/SafeBypass.vst3", false));
        host.sync_state(&state)
            .expect("disabled unloaded slot skips DLL load");
        assert!(!host.rack.has_active_plugins());
        assert_eq!(host.instance_count(), 0);

        // Resilient restore logs and skips failing enabled slots without aborting.
        state.channels[0]
            .plugins
            .push(slot("Broken", "Z:/missing/Broken.vst3", true));
        let failed = host.sync_state_resilient(&state);
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].0, state.channels[0].id);
        assert_eq!(failed[0].1, state.channels[0].plugins[1].slot_id);
        assert!(!host.rack.has_active_plugins());
    }
}
