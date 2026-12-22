//! Automatic Adaptive Frequency Hopping (AFH) for the 2.4 GHz SmartRF link (M3 0.50).
//!
//! Dongle 1.05 accepts any 5-byte BLE channel map with >= 2 bits set in `OP_CONNECT_REQUEST` (`0x30009F5C`), with no
//! mid-connection map-update opcode. This controller continuously monitors per-channel event failure and retry rates;
//! when an active channel degrades (e.g. >= 10 % fail) or overall loss rises (>= 8 %), it waits for a brief typing
//! pause, switches to the 18-channel `wide` map (`RF ch 8..=76`) for ~15 s (`PROBE_EVENTS`), scores every channel by
//! failure rate, retries, and adjacent-channel bleed, picks the optimal 3- or 4-channel set (>= 8 MHz spacing), and
//! applies the new map if it beats the current one by at least `IMPROVE_MARGIN`.

#[cfg(not(test))]
use crate::srf::{self, EventOutcome};
#[cfg(test)]
mod srf {
    pub const CHANNEL_MAP_WIDE: [u8; 5] = [0xFC, 0xFF, 0xFF, 0xFF, 0x1F];
    #[derive(Clone, Copy, Debug)]
    pub struct EventOutcome {
        pub channel: u8,
        pub ok: bool,
        pub tries: u8,
    }
}
#[cfg(test)]
use srf::EventOutcome;

/// Candidate 4 MHz slots (indices 2..=36 -> RF channels 8..=76).
pub const SLOTS: usize = 18;
/// Target channel count range for clean well-spaced (`>= 8 MHz`) maps: always pick at least `MIN_CH` when available,
/// and widen up to `MAX_CH` when extra clean channels exist so a single new interferer affects fewer hops.
const MIN_CH: usize = 4;
const MAX_CH: usize = 6;
/// Extra channels (5..=6) are only added when their effective score is within this margin of the current mean and
/// their own base score stays at or below `MAX_EXTRA_CH_BASE`.
const ADD_CH_MARGIN: u32 = 30;
const MAX_EXTRA_CH_BASE: u32 = 60;
/// Events per monitoring window before resetting stale stats (~20 s).
const WINDOW_EVENTS: u16 = 200;
/// Events per wide-band probe (~14.8 s, 4 full 37-event hop cycles).
const PROBE_EVENTS: u16 = 148;
/// Shorter wide-band probe when entered mid-typing under urgent fallback (~7.4 s, 2 hop cycles, >= 4 samples/ch).
const URGENT_PROBE_EVENTS: u16 = 74;
/// Safety bound in case a probe loses link or stalls (ms).
const PROBE_TIMEOUT_MS: u64 = 30_000;
/// Minimum cooldown after a successful switch (ms).
const COOLDOWN_MS: u64 = 180_000;
/// Minimum spacing from `probe_started_ms` (~75 s after a 15 s probe) before severe loss or link loss can bypass cooldown.
const EMERGENCY_FLOOR_MS: u64 = 90_000;
/// Longer cooldown when a probe did not find a sufficiently better map (ms).
const BACKOFF_COOLDOWN_MS: u64 = 300_000;
/// Soft penalty (milli-penalty) carried into the next probe for channels that just degraded, so bursty interference
/// that pauses during the probe does not immediately get re-picked.
const BAD_SLOT_PENALTY: u32 = 120;
/// Preferred typing-idle pause before disconnecting to start a `wide` probe (ms).
const IDLE_PROBE_MS: u64 = 8_000;
/// Under severe loss, after waiting `MAX_WAIT_PROBE_MS` without an 8 s pause, start probing on a shorter key-up pause.
const MAX_WAIT_PROBE_MS: u64 = 15_000;
const URGENT_PROBE_MS: u64 = 1_000;
/// Consecutive failed events (~400 ms stall) that arm a severe probe and bypass cooldown.
const SEVERE_CONSEC_FAILED: u8 = 4;
/// Preferred typing-idle pause before applying a finished probe's new map (ms).
const IDLE_APPLY_MS: u64 = 300;
/// Maximum wait before accepting a shorter pause while leaving `wide` (ms).
const MAX_WAIT_APPLY_MS: u64 = 2_000;
const URGENT_APPLY_MS: u64 = 100;
/// Required improvement in milli-penalty per event (~2.5 % fail rate) to justify switching away from `prev_map`.
const IMPROVE_MARGIN: u32 = 25;

/// RF channel (8..=76, step 4) for slot `0..SLOTS`.
pub const fn slot_to_rf(s: usize) -> u8 {
    (s as u8 + 2) * 4
}

/// BLE channel index (2..=36, step 2) for slot `0..SLOTS`.
pub const fn slot_to_index(s: usize) -> u8 {
    (s as u8 + 1) * 2
}

/// Slot `0..SLOTS` for a 4 MHz RF channel, if in `8..=76`.
pub const fn rf_to_slot(rf: u8) -> Option<usize> {
    if rf >= 8 && rf <= 76 && rf % 4 == 0 {
        Some((rf / 4 - 2) as usize)
    } else {
        None
    }
}

/// Build a 5-byte SmartRF channel map from a bitmask over slots `0..SLOTS`.
pub fn slots_to_map(mask: u32) -> [u8; 5] {
    let mut map = [0u8; 5];
    for s in 0..SLOTS {
        if mask >> s & 1 != 0 {
            let idx = slot_to_index(s) as usize;
            map[idx / 8] |= 1 << (idx % 8);
        }
    }
    map
}

/// Bitmask over slots `0..SLOTS` present in a 5-byte SmartRF channel map (accepting either index `2k` or `2k+1`).
pub fn map_to_slots(map: [u8; 5]) -> u32 {
    let mut mask = 0u32;
    for s in 0..SLOTS {
        let idx = slot_to_index(s) as usize;
        let even = map[idx / 8] >> (idx % 8) & 1 != 0;
        let odd = idx + 1 < 37 && (map[(idx + 1) / 8] >> ((idx + 1) % 8) & 1 != 0);
        if even || odd {
            mask |= 1 << s;
        }
    }
    mask
}

/// Per-slot event and retry counts (6 bytes).
#[derive(Clone, Copy, Debug)]
pub struct SlotStats {
    pub events: u16,
    pub failed: u16,
    /// Extra tries beyond the normal 2 tries per answered event (lead + 1–2 tries).
    pub extra_tries: u16,
}

impl SlotStats {
    pub const ZERO: Self = Self { events: 0, failed: 0, extra_tries: 0 };

    fn record(&mut self, ok: bool, tries: u8) {
        self.events = self.events.saturating_add(1);
        if ok {
            self.extra_tries = self.extra_tries.saturating_add(tries.saturating_sub(2).min(48) as u16);
        } else {
            self.failed = self.failed.saturating_add(1);
        }
    }

    /// Milli-penalty per event: 10 % fail ≈ 100, 1 extra try per event ≈ 20.
    pub fn base_score(&self) -> u32 {
        (self.failed as u32 * 1000 + self.extra_tries as u32 * 20) / self.events.max(1) as u32
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Monitoring,
    WantProbe,
    EnteringProbe,
    Probing,
    WantApply,
    Applying,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Monitoring => "monitoring",
            Phase::WantProbe => "want-probe",
            Phase::EnteringProbe => "entering-probe",
            Phase::Probing => "probing",
            Phase::WantApply => "want-apply",
            Phase::Applying => "applying",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reason {
    ChannelDegraded { rf: u8, failed: u16, events: u16 },
    WindowDegraded { failed: u16, events: u16 },
    BurstStall { consec: u8 },
    LinkLost,
    ManualProbe,
}

#[derive(Clone, Copy, Debug)]
pub struct PollCtx {
    pub now_ms: u64,
    pub connected: bool,
    pub switching: bool,
    pub queued: usize,
    pub no_keys_held: bool,
    pub idle_ms: u64,
    pub current_map: [u8; 5],
}

#[derive(Clone, Copy, Debug)]
pub struct Action {
    pub map: [u8; 5],
    pub entering_probe: bool,
    pub reason: Reason,
    pub prev_mean: u32,
    pub new_mean: u32,
}

#[derive(Clone, Copy, Debug)]
pub enum LogEvent {
    ProbeStarted,
    Applied { map: [u8; 5], changed: bool, prev_mean: u32, new_mean: u32 },
}

pub struct Controller {
    enabled: bool,
    phase: Phase,
    active_map: [u8; 5],
    prev_map: [u8; 5],
    target_map: [u8; 5],
    reason: Reason,
    forced: bool,
    severe_probe: bool,
    urgent_probe: bool,
    consec_failed: u8,
    improved: bool,
    prev_mean: u32,
    new_mean: u32,
    wait_since_ms: u64,
    probe_started_ms: u64,
    cooldown_until_ms: u64,
    last_bad_mask: u32,
    window: [SlotStats; SLOTS],
    window_events: u16,
    probe: [SlotStats; SLOTS],
    probe_events: u16,
    last_probe: [SlotStats; SLOTS],
    has_probe: bool,
    probes: u32,
    switches: u32,
}

impl Controller {
    pub const fn new(initial_map: [u8; 5]) -> Self {
        Self {
            enabled: true,
            phase: Phase::Monitoring,
            active_map: initial_map,
            prev_map: initial_map,
            target_map: initial_map,
            reason: Reason::ManualProbe,
            forced: false,
            severe_probe: false,
            urgent_probe: false,
            consec_failed: 0,
            improved: true,
            prev_mean: 0,
            new_mean: 0,
            wait_since_ms: 0,
            probe_started_ms: 0,
            cooldown_until_ms: 0,
            last_bad_mask: 0,
            window: [SlotStats::ZERO; SLOTS],
            window_events: 0,
            probe: [SlotStats::ZERO; SLOTS],
            probe_events: 0,
            last_probe: [SlotStats::ZERO; SLOTS],
            has_probe: false,
            probes: 0,
            switches: 0,
        }
    }

    /// All-zero state for `.bss` placement; call [`Self::init_defaults`] before use.
    pub const fn zeroed() -> Self {
        Self {
            enabled: false,
            phase: Phase::Monitoring,
            active_map: [0; 5],
            prev_map: [0; 5],
            target_map: [0; 5],
            reason: Reason::ChannelDegraded { rf: 0, failed: 0, events: 0 },
            forced: false,
            severe_probe: false,
            urgent_probe: false,
            consec_failed: 0,
            improved: false,
            prev_mean: 0,
            new_mean: 0,
            wait_since_ms: 0,
            probe_started_ms: 0,
            cooldown_until_ms: 0,
            last_bad_mask: 0,
            window: [SlotStats::ZERO; SLOTS],
            window_events: 0,
            probe: [SlotStats::ZERO; SLOTS],
            probe_events: 0,
            last_probe: [SlotStats::ZERO; SLOTS],
            has_probe: false,
            probes: 0,
            switches: 0,
        }
    }

    pub fn init_defaults(&mut self, initial_map: [u8; 5]) {
        self.enabled = true;
        self.active_map = initial_map;
        self.prev_map = initial_map;
        self.target_map = initial_map;
        self.reason = Reason::ManualProbe;
        self.improved = true;
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn active_map(&self) -> [u8; 5] {
        self.active_map
    }

    pub fn set_initial_map(&mut self, map: [u8; 5]) {
        self.active_map = map;
        self.prev_map = map;
        self.target_map = map;
    }

    pub fn probes(&self) -> u32 {
        self.probes
    }

    pub fn switches(&self) -> u32 {
        self.switches
    }

    pub fn window(&self) -> &[SlotStats; SLOTS] {
        &self.window
    }

    pub fn last_probe(&self) -> Option<&[SlotStats; SLOTS]> {
        self.has_probe.then_some(&self.last_probe)
    }

    pub fn cooldown_remaining_ms(&self, now_ms: u64) -> u64 {
        self.cooldown_until_ms.saturating_sub(now_ms)
    }

    /// Enable or disable automatic AFH. If disabled mid-probe, returns `Some(prev_map)` so the caller can restore it.
    pub fn set_enabled(&mut self, on: bool, current_map: [u8; 5]) -> Option<[u8; 5]> {
        self.enabled = on;
        if on {
            self.active_map = current_map;
            return None;
        }
        self.forced = false;
        self.severe_probe = false;
        self.urgent_probe = false;
        self.consec_failed = 0;
        let restore = match self.phase {
            Phase::EnteringProbe | Phase::Probing | Phase::WantApply => Some(self.prev_map),
            _ => None,
        };
        if self.phase != Phase::Applying {
            self.phase = Phase::Monitoring;
            self.last_bad_mask = 0;
            self.window = [SlotStats::ZERO; SLOTS];
            self.window_events = 0;
        }
        restore
    }

    /// Called when the user selects a channel map manually (`radio map ...`): disables automatic AFH.
    pub fn on_manual_map(&mut self, map: [u8; 5]) {
        self.enabled = false;
        self.forced = false;
        self.severe_probe = false;
        self.urgent_probe = false;
        self.consec_failed = 0;
        self.phase = Phase::Monitoring;
        self.active_map = map;
        self.prev_map = map;
        self.target_map = map;
        self.last_bad_mask = 0;
        self.window = [SlotStats::ZERO; SLOTS];
        self.window_events = 0;
    }

    /// Called when the radio stops (`radio_off` / USB switch): returns `active_map` to restore and resets any in-flight probe.
    #[inline(always)]
    pub fn on_stop(&mut self) -> [u8; 5] {
        self.forced = false;
        self.severe_probe = false;
        self.urgent_probe = false;
        self.consec_failed = 0;
        self.phase = Phase::Monitoring;
        self.last_bad_mask = 0;
        self.window = [SlotStats::ZERO; SLOTS];
        self.window_events = 0;
        self.active_map
    }

    /// Trigger an immediate wide-band probe (`radio afh probe`), bypassing cooldown and idle wait.
    pub fn force_probe(&mut self, now_ms: u64, current_map: [u8; 5]) {
        self.forced = true;
        match self.phase {
            Phase::Monitoring => {
                self.prev_map = current_map;
                self.reason = Reason::ManualProbe;
                self.wait_since_ms = now_ms;
                self.phase = Phase::WantProbe;
            }
            Phase::WantProbe | Phase::EnteringProbe | Phase::Probing | Phase::WantApply | Phase::Applying => {}
        }
    }

    pub fn on_link_lost(&mut self, now_ms: u64) {
        if !self.enabled {
            return;
        }
        if self.phase == Phase::Monitoring
            && (now_ms >= self.cooldown_until_ms
                || now_ms >= self.probe_started_ms.saturating_add(EMERGENCY_FLOOR_MS))
        {
            self.prev_map = self.active_map;
            self.last_bad_mask = 0;
            self.severe_probe = true;
            self.reason = Reason::LinkLost;
            self.wait_since_ms = now_ms;
            self.phase = Phase::WantProbe;
        }
    }

    pub fn on_event(&mut self, ev: EventOutcome, now_ms: u64) {
        let Some(slot) = rf_to_slot(ev.channel) else { return };
        match self.phase {
            Phase::Monitoring => {
                self.consec_failed = if ev.ok { 0 } else { self.consec_failed.saturating_add(1) };
                self.window[slot].record(ev.ok, ev.tries);
                self.window_events = self.window_events.saturating_add(1);
                if !self.enabled {
                    if self.window_events >= WINDOW_EVENTS {
                        self.window = [SlotStats::ZERO; SLOTS];
                        self.window_events = 0;
                    }
                    return;
                }
                let (mut tot_ev, mut tot_fail, mut bad_mask) = (0u32, 0u32, 0u32);
                for (i, st) in self.window.iter().enumerate() {
                    tot_ev += st.events as u32;
                    tot_fail += st.failed as u32;
                    if st.failed >= 6 || (st.events >= 30 && st.failed as u32 * 20 >= st.events as u32 * 3) {
                        bad_mask |= 1 << i;
                    }
                }
                let s = self.window[slot];
                let ch_bad = (bad_mask >> slot & 1) != 0;
                let win_bad = (tot_ev >= 120 && tot_fail * 10 >= tot_ev) || tot_fail >= 20;
                let burst_severe = self.consec_failed >= SEVERE_CONSEC_FAILED;

                if ch_bad || win_bad || burst_severe {
                    let severe = burst_severe || (tot_fail >= 20 && tot_fail * 4 >= tot_ev);
                    let can_probe = now_ms >= self.cooldown_until_ms
                        || (severe && now_ms >= self.probe_started_ms.saturating_add(EMERGENCY_FLOOR_MS));
                    if can_probe {
                        self.prev_map = self.active_map;
                        self.last_bad_mask = bad_mask | if ch_bad || burst_severe { 1 << slot } else { 0 };
                        self.severe_probe = burst_severe;
                        self.reason = if ch_bad {
                            Reason::ChannelDegraded { rf: ev.channel, failed: s.failed, events: s.events }
                        } else if win_bad {
                            Reason::WindowDegraded { failed: tot_fail as u16, events: tot_ev as u16 }
                        } else {
                            Reason::BurstStall { consec: self.consec_failed }
                        };
                        self.wait_since_ms = now_ms;
                        self.phase = Phase::WantProbe;
                        return;
                    }
                }
                if self.window_events >= WINDOW_EVENTS {
                    self.window = [SlotStats::ZERO; SLOTS];
                    self.window_events = 0;
                }
            }
            Phase::WantProbe => {
                self.consec_failed = if ev.ok { 0 } else { self.consec_failed.saturating_add(1) };
                if self.consec_failed >= SEVERE_CONSEC_FAILED {
                    self.severe_probe = true;
                }
            }
            Phase::Probing => {
                self.probe[slot].record(ev.ok, ev.tries);
                self.probe_events = self.probe_events.saturating_add(1);
                let target = if self.urgent_probe { URGENT_PROBE_EVENTS } else { PROBE_EVENTS };
                if self.probe_events >= target {
                    self.finish_probe(now_ms);
                }
            }
            _ => {}
        }
    }

    pub fn on_connected(&mut self, current_map: [u8; 5], now_ms: u64) -> Option<LogEvent> {
        self.consec_failed = 0;
        match self.phase {
            Phase::EnteringProbe if current_map == srf::CHANNEL_MAP_WIDE => {
                self.probe = [SlotStats::ZERO; SLOTS];
                self.probe_events = 0;
                self.probe_started_ms = now_ms;
                self.severe_probe = false;
                self.phase = Phase::Probing;
                Some(LogEvent::ProbeStarted)
            }
            Phase::Applying => {
                let changed = current_map != self.prev_map;
                self.active_map = current_map;
                self.cooldown_until_ms = now_ms + if self.improved { COOLDOWN_MS } else { BACKOFF_COOLDOWN_MS };
                self.window = [SlotStats::ZERO; SLOTS];
                self.window_events = 0;
                self.last_bad_mask = 0;
                self.forced = false;
                self.severe_probe = false;
                self.urgent_probe = false;
                self.probes = self.probes.saturating_add(1);
                if changed {
                    self.switches = self.switches.saturating_add(1);
                }
                self.phase = Phase::Monitoring;
                Some(LogEvent::Applied { map: current_map, changed, prev_mean: self.prev_mean, new_mean: self.new_mean })
            }
            _ => {
                if self.phase == Phase::Monitoring {
                    self.active_map = current_map;
                }
                None
            }
        }
    }

    pub fn poll(&mut self, ctx: PollCtx) -> Option<Action> {
        let base_ready = ctx.connected && !ctx.switching && ctx.queued == 0 && ctx.no_keys_held;
        let waited = ctx.now_ms.saturating_sub(self.wait_since_ms);
        let ready_to_probe = base_ready
            && (self.forced
                || ctx.idle_ms >= IDLE_PROBE_MS
                || (self.severe_probe && waited >= MAX_WAIT_PROBE_MS && ctx.idle_ms >= URGENT_PROBE_MS));
        let ready_to_apply = base_ready
            && (self.forced
                || ctx.idle_ms >= IDLE_APPLY_MS
                || (waited >= MAX_WAIT_APPLY_MS && ctx.idle_ms >= URGENT_APPLY_MS));

        match self.phase {
            Phase::WantProbe if ready_to_probe => {
                self.prev_map = ctx.current_map;
                self.probe = [SlotStats::ZERO; SLOTS];
                self.probe_events = 0;
                self.probe_started_ms = ctx.now_ms;
                self.urgent_probe = !self.forced && ctx.idle_ms < IDLE_PROBE_MS;
                self.phase = Phase::EnteringProbe;
                Some(Action {
                    map: srf::CHANNEL_MAP_WIDE,
                    entering_probe: true,
                    reason: self.reason,
                    prev_mean: 0,
                    new_mean: 0,
                })
            }
            Phase::EnteringProbe if ctx.connected && !ctx.switching => {
                self.phase = Phase::WantProbe;
                None
            }
            Phase::EnteringProbe if ctx.now_ms.saturating_sub(self.probe_started_ms) >= PROBE_TIMEOUT_MS => {
                self.target_map = self.prev_map;
                self.improved = false;
                self.wait_since_ms = ctx.now_ms;
                self.phase = Phase::WantApply;
                None
            }
            Phase::Probing
                if !self.forced
                    && self.probe_events >= URGENT_PROBE_EVENTS
                    && (!ctx.no_keys_held || ctx.queued > 0 || ctx.idle_ms < URGENT_PROBE_MS) =>
            {
                self.finish_probe(ctx.now_ms);
                None
            }
            Phase::Probing if ctx.now_ms.saturating_sub(self.probe_started_ms) >= PROBE_TIMEOUT_MS => {
                if self.probe_events >= SLOTS as u16 {
                    self.finish_probe(ctx.now_ms);
                } else {
                    self.target_map = self.prev_map;
                    self.improved = false;
                    self.wait_since_ms = ctx.now_ms;
                    self.phase = Phase::WantApply;
                }
                None
            }
            Phase::WantApply if ready_to_apply => {
                self.phase = Phase::Applying;
                Some(Action {
                    map: self.target_map,
                    entering_probe: false,
                    reason: self.reason,
                    prev_mean: self.prev_mean,
                    new_mean: self.new_mean,
                })
            }
            Phase::Applying if ctx.connected && !ctx.switching => {
                self.phase = Phase::WantApply;
                None
            }
            Phase::Applying if ctx.now_ms.saturating_sub(self.wait_since_ms) >= PROBE_TIMEOUT_MS => {
                self.active_map = ctx.current_map;
                self.cooldown_until_ms = ctx.now_ms.saturating_add(BACKOFF_COOLDOWN_MS);
                self.window = [SlotStats::ZERO; SLOTS];
                self.window_events = 0;
                self.last_bad_mask = 0;
                self.forced = false;
                self.severe_probe = false;
                self.urgent_probe = false;
                self.phase = Phase::Monitoring;
                None
            }
            _ => None,
        }
    }

    fn finish_probe(&mut self, now_ms: u64) {
        self.last_probe = self.probe;
        self.has_probe = true;
        let (target, mut improved, prev_mean, new_mean) =
            select_channels(&self.probe, self.prev_map, self.last_bad_mask);
        let mut probe_fail = 0u32;
        for st in &self.probe {
            probe_fail += st.failed as u32;
        }
        if new_mean >= 40 && probe_fail * 5 >= self.probe_events as u32 {
            improved = false;
        }
        self.target_map = target;
        self.improved = improved;
        self.prev_mean = prev_mean;
        self.new_mean = new_mean;
        self.wait_since_ms = now_ms;
        self.phase = Phase::WantApply;
    }
}

/// Select up to `MAX_CH` (4..=6) clean well-spaced (`>= 8 MHz` apart) channels from probe statistics.
/// Returns `(chosen_map, improved_over_prev, prev_mean_score, candidate_mean_score)`.
fn select_channels(probe: &[SlotStats; SLOTS], prev_map: [u8; 5], bad_mask: u32) -> ([u8; 5], bool, u32, u32) {
    let mut base = [u32::MAX / 2; SLOTS];
    for s in 0..SLOTS {
        if probe[s].events > 0 {
            base[s] = probe[s].base_score() + if bad_mask >> s & 1 != 0 { BAD_SLOT_PENALTY } else { 0 };
        }
    }

    let mut eff = [u32::MAX / 2; SLOTS];
    for s in 0..SLOTS {
        if probe[s].events == 0 {
            continue;
        }
        let mut bleed = 0u32;
        if s > 0 && probe[s - 1].events > 0 {
            bleed += base[s - 1].min(1000);
        }
        if s + 1 < SLOTS && probe[s + 1].events > 0 {
            bleed += base[s + 1].min(1000);
        }
        eff[s] = base[s] + bleed / 16;
    }

    let mut best_mask = 0u32;
    let mut best_len = 0u32;
    let mut sum_eff = 0u32;

    while (best_len as usize) < MAX_CH {
        let blocked = best_mask | (best_mask << 1) | (best_mask >> 1);
        let near_lo = best_mask << 2;
        let near_hi = best_mask >> 2;
        let mut best_s = SLOTS;
        let mut best_sc = u32::MAX;
        for s in 0..SLOTS {
            if probe[s].events == 0 || (blocked >> s & 1 != 0) {
                continue;
            }
            let near = ((near_lo >> s) & 1) + ((near_hi >> s) & 1);
            let score = eff[s].saturating_add(near * 15);
            if score < best_sc {
                best_sc = score;
                best_s = s;
            }
        }
        if best_s == SLOTS {
            break;
        }
        if (best_len as usize) >= MIN_CH
            && (base[best_s] > MAX_EXTRA_CH_BASE
                || eff[best_s].saturating_mul(best_len) > sum_eff.saturating_add(ADD_CH_MARGIN * best_len))
        {
            break;
        }
        best_mask |= 1 << best_s;
        best_len += 1;
        sum_eff = sum_eff.saturating_add(eff[best_s]);
    }

    if best_len < 2 {
        let mut s1 = None;
        let mut s2 = None;
        for s in 0..SLOTS {
            if probe[s].events == 0 {
                continue;
            }
            if s1.is_none_or(|x| eff[s] < eff[x]) {
                s2 = s1;
                s1 = Some(s);
            } else if s2.is_none_or(|x| eff[s] < eff[x]) {
                s2 = Some(s);
            }
        }
        if let (Some(a), Some(b)) = (s1, s2) {
            best_mask = (1 << a) | (1 << b);
            best_len = 2;
        } else {
            return (prev_map, false, 0, 0);
        }
    }

    let mut cand_sum = 0u32;
    for s in 0..SLOTS {
        if best_mask >> s & 1 != 0 {
            cand_sum += base[s];
        }
    }
    let cand_mean = cand_sum / best_len;

    let prev_mask = map_to_slots(prev_map);
    let (mut prev_sum, mut prev_n) = (0u32, 0u32);
    for s in 0..SLOTS {
        if (prev_mask >> s & 1 != 0) && probe[s].events > 0 {
            prev_sum += base[s];
            prev_n += 1;
        }
    }
    let prev_mean = if prev_n > 0 { prev_sum / prev_n } else { u32::MAX / 2 };

    let cand_map = slots_to_map(best_mask);
    let improved = prev_map == srf::CHANNEL_MAP_WIDE
        || (cand_map != prev_map && cand_mean.saturating_add(IMPROVE_MARGIN) <= prev_mean);
    let target = if improved { cand_map } else { prev_map };
    (target, improved, prev_mean, cand_mean)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(now_ms: u64, idle_ms: u64, current_map: [u8; 5]) -> PollCtx {
        PollCtx {
            connected: true,
            switching: false,
            queued: 0,
            no_keys_held: true,
            now_ms,
            idle_ms,
            current_map,
        }
    }

    #[test]
    fn high_retries_below_fail_threshold_do_not_probe() {
        let map = slots_to_map((1 << 1) | (1 << 3) | (1 << 6) | (1 << 12)); // ch 12, 20, 32, 56
        let mut c = Controller::new(map);
        // 4/40 failures (10% < 15%) + heavy idle retries must not kick AFH off an otherwise healthy map.
        for i in 0..40 {
            let ok = i % 10 != 9;
            c.on_event(EventOutcome { channel: 12, ok, tries: if ok { 16 } else { 20 } }, 1_000 + i * 50);
        }
        assert_eq!(c.phase(), Phase::Monitoring);
        assert!(c.poll(ctx(20_000, 10_000, map)).is_none());
    }

    #[test]
    fn degradation_waits_for_idle_and_severe_uses_urgent_fallback() {
        let map = slots_to_map((1 << 1) | (1 << 3) | (1 << 6) | (1 << 12));
        let mut c = Controller::new(map);
        // 5/30 non-consecutive failures on ch 12 (16.7%, non-severe) -> WantProbe, waiting full 8 s idle past 15 s.
        for i in 0..30 {
            let ok = i % 6 != 0;
            c.on_event(EventOutcome { channel: 12, ok, tries: if ok { 1 } else { 60 } }, 1_000 + i * 100);
        }
        assert_eq!(c.phase(), Phase::WantProbe);
        assert!(c.poll(ctx(5_000, 1_500, map)).is_none(), "non-severe probe must not fire mid-typing");
        assert!(c.poll(ctx(20_000, 7_999, map)).is_none(), "non-severe probe must wait full 8 s idle");
        let act = c.poll(ctx(20_001, 8_000, map)).expect("expected probe start");
        assert!(act.entering_probe);
        assert_eq!(act.map, srf::CHANNEL_MAP_WIDE);

        // Single-channel heavy loss (6/18) still stays behind the 8 s idle gate (not urgent mid-typing) and does not
        // bypass cooldown on an otherwise healthy map.
        let mut c_ch = Controller::new(map);
        for i in 0..18 {
            let ok = i % 3 != 0; // 6/18 failed on ch 12, non-consecutive
            c_ch.on_event(EventOutcome { channel: 12, ok, tries: if ok { 1 } else { 60 } }, 1_000 + i * 100);
        }
        assert_eq!(c_ch.phase(), Phase::WantProbe);
        assert!(c_ch.poll(ctx(30_000, 1_500, map)).is_none(), "ch_bad must not urgent-probe mid-typing");

        // Consecutive failures arm urgent WantProbe (Reason::BurstStall): waits 8 s initially, then falls back to
        // 1 s pause after MAX_WAIT_PROBE_MS (15 s) and uses the shorter URGENT_PROBE_EVENTS (74) probe.
        let mut c2 = Controller::new(map);
        for i in 0..SEVERE_CONSEC_FAILED {
            let ch = [12u8, 20, 32, 56][i as usize % 4];
            c2.on_event(EventOutcome { channel: ch, ok: false, tries: 30 }, 1_000 + i as u64 * 25);
        }
        assert_eq!(c2.phase(), Phase::WantProbe);
        assert!(c2.poll(ctx(9_000, 1_500, map)).is_none(), "must not urgent-probe before MAX_WAIT_PROBE_MS");
        assert!(c2.poll(ctx(17_000, 999, map)).is_none(), "urgent probe still requires URGENT_PROBE_MS pause");
        let act2 = c2.poll(ctx(17_000, 1_000, map)).expect("expected urgent probe after 15 s wait + 1 s pause");
        assert!(act2.entering_probe);
        assert_eq!(act2.reason, Reason::BurstStall { consec: SEVERE_CONSEC_FAILED });
        c2.on_connected(srf::CHANNEL_MAP_WIDE, 17_100);
        for i in 0..URGENT_PROBE_EVENTS {
            let slot = (i as usize) % SLOTS;
            let ok = matches!(slot, 0 | 3 | 6 | 9);
            c2.on_event(EventOutcome { channel: slot_to_rf(slot), ok, tries: if ok { 1 } else { 60 } }, 17_200 + i as u64 * 100);
        }
        assert_eq!(c2.phase(), Phase::WantApply, "urgent probe must finish after URGENT_PROBE_EVENTS");
    }

    #[test]
    fn aborted_switch_returns_to_want_probe_and_want_apply() {
        let map = slots_to_map((1 << 1) | (1 << 4) | (1 << 7) | (1 << 14));
        let mut c = Controller::new(map);
        c.on_link_lost(1_000);
        let act = c.poll(ctx(9_000, 8_000, map)).expect("start probe");
        assert!(act.entering_probe);
        assert_eq!(c.phase(), Phase::EnteringProbe);
        // Simulate switch_channel_map aborting (connected=true, switching=false): returns to WantProbe.
        assert!(c.poll(ctx(9_400, 100, map)).is_none());
        assert_eq!(c.phase(), Phase::WantProbe);
        // Retries cleanly on the next 8 s idle pause.
        let retry = c.poll(ctx(18_000, 8_000, map)).expect("retry probe after abort");
        assert!(retry.entering_probe);
        assert_eq!(c.phase(), Phase::EnteringProbe);
        c.on_connected(srf::CHANNEL_MAP_WIDE, 18_500);
        for i in 0..PROBE_EVENTS {
            let slot = (i as usize) % SLOTS;
            let ok = matches!(slot, 0 | 2 | 16);
            c.on_event(EventOutcome { channel: slot_to_rf(slot), ok, tries: if ok { 1 } else { 96 } }, 19_000 + i as u64 * 100);
        }
        let apply = c.poll(ctx(35_000, 1_500, srf::CHANNEL_MAP_WIDE)).expect("apply map");
        assert!(!apply.entering_probe);
        assert_eq!(c.phase(), Phase::Applying);
        // Simulate apply switch aborting: returns to WantApply and retries cleanly.
        assert!(c.poll(ctx(35_400, 100, srf::CHANNEL_MAP_WIDE)).is_none());
        assert_eq!(c.phase(), Phase::WantApply);
        let apply_retry = c.poll(ctx(37_000, 1_500, srf::CHANNEL_MAP_WIDE)).expect("retry apply after abort");
        assert!(!apply_retry.entering_probe);
    }

    #[test]
    fn probe_selects_clean_map_and_applies_promptly() {
        let bad_map = slots_to_map((1 << 2) | (1 << 8) | (1 << 11) | (1 << 14));
        let mut c = Controller::new(bad_map);
        c.on_link_lost(1_000);
        let start = c.poll(ctx(9_000, 8_000, bad_map)).expect("probe starts after 8 s idle");
        assert!(start.entering_probe);
        assert_eq!(start.map, srf::CHANNEL_MAP_WIDE);
        c.on_connected(srf::CHANNEL_MAP_WIDE, 3_000);
        assert_eq!(c.phase(), Phase::Probing);

        // Feed PROBE_EVENTS across all 18 slots; slots 0, 3, 6, 9 are spotless, others fail.
        for i in 0..PROBE_EVENTS {
            let slot = (i as usize) % SLOTS;
            let ch = slot_to_rf(slot);
            let ok = matches!(slot, 0 | 3 | 6 | 9);
            c.on_event(EventOutcome { channel: ch, ok, tries: if ok { 1 } else { 96 } }, 3_500 + i as u64 * 100);
        }
        assert_eq!(c.phase(), Phase::WantApply);
        assert!(c.poll(ctx(19_000, 299, srf::CHANNEL_MAP_WIDE)).is_none());
        let act = c.poll(ctx(20_000, 300, srf::CHANNEL_MAP_WIDE)).expect("apply after 300 ms idle");
        assert!(!act.entering_probe);
        let want = slots_to_map((1 << 0) | (1 << 3) | (1 << 6) | (1 << 9));
        assert_eq!(act.map, want);

        // When 6 well-spaced slots are spotless, AFH widens to 6 channels instead of stopping at 4.
        let mut probe6 = [SlotStats::ZERO; SLOTS];
        for s in 0..SLOTS {
            let ok = matches!(s, 0 | 3 | 6 | 9 | 12 | 15);
            for _ in 0..16 {
                probe6[s].record(ok, if ok { 1 } else { 30 });
            }
        }
        let (map6, improved, _, new_mean) = select_channels(&probe6, bad_map, 0);
        assert!(improved);
        assert_eq!(new_mean, 0);
        assert_eq!(map6, slots_to_map((1 << 0) | (1 << 3) | (1 << 6) | (1 << 9) | (1 << 12) | (1 << 15)));
    }

    #[test]
    fn single_channel_noise_respects_cooldown() {
        let map = slots_to_map((1 << 1) | (1 << 3) | (1 << 6) | (1 << 12));
        let mut c = Controller::new(map);
        c.on_link_lost(1_000);
        let _ = c.poll(ctx(9_000, 8_000, map)).expect("probe");
        c.on_connected(srf::CHANNEL_MAP_WIDE, 9_100);
        for i in 0..PROBE_EVENTS {
            let slot = (i as usize) % SLOTS;
            let ok = matches!(slot, 0 | 3 | 6 | 9);
            c.on_event(EventOutcome { channel: slot_to_rf(slot), ok, tries: if ok { 1 } else { 60 } }, 9_200 + i as u64 * 100);
        }
        let apply = c.poll(ctx(25_000, 300, srf::CHANNEL_MAP_WIDE)).expect("apply");
        c.on_connected(apply.map, 25_100);
        assert_eq!(c.phase(), Phase::Monitoring);

        // Past EMERGENCY_FLOOR_MS (90 s), still inside COOLDOWN_MS (180 s): 6/18 fails on one channel while the other
        // 3 channels are clean (6/126 = 4.8% overall) and moderate 18% window noise (< 25%) must NOT bypass cooldown.
        let chs = [slot_to_rf(0), slot_to_rf(3), slot_to_rf(6), slot_to_rf(9)];
        for i in 0..126u64 {
            let ch = chs[(i % 4) as usize];
            let ok = !(ch == chs[0] && (i / 4) < 18 && (i / 4) % 3 == 0);
            c.on_event(EventOutcome { channel: ch, ok, tries: if ok { 1 } else { 60 } }, 110_000 + i * 100);
        }
        assert_eq!(c.phase(), Phase::Monitoring);
        // 18% overall failure (24/133, non-consecutive) must also respect cooldown (< 25% severe threshold).
        for i in 0..133u64 {
            let ch = chs[(i % 4) as usize];
            let ok = i % 6 != 0;
            c.on_event(EventOutcome { channel: ch, ok, tries: if ok { 1 } else { 60 } }, 130_000 + i * 100);
        }
        assert_eq!(c.phase(), Phase::Monitoring);
    }

    #[test]
    fn typing_shortens_idle_probe_and_broadband_noise_backs_off() {
        let map = slots_to_map((1 << 1) | (1 << 3) | (1 << 6) | (1 << 12));
        let mut c = Controller::new(map);
        c.on_link_lost(1_000);
        let start = c.poll(ctx(9_000, 8_000, map)).expect("idle probe start");
        assert!(start.entering_probe);
        c.on_connected(srf::CHANNEL_MAP_WIDE, 9_100);

        // Feed URGENT_PROBE_EVENTS (74) under broadband noise (~45% fail overall, best slots still 1/4 fail >= 40).
        for i in 0..URGENT_PROBE_EVENTS {
            let slot = (i as usize) % SLOTS;
            let round = i / SLOTS as u16;
            let best = matches!(slot, 0 | 3 | 6 | 9);
            let ok = if best { round > 0 } else { round % 2 == 0 };
            c.on_event(EventOutcome { channel: slot_to_rf(slot), ok, tries: if ok { 3 } else { 60 } }, 9_200 + i as u64 * 100);
        }
        assert_eq!(c.phase(), Phase::Probing, "idle probe keeps running while user stays idle");

        // Typing resumes mid-probe -> finishes immediately at URGENT_PROBE_EVENTS instead of waiting for 148.
        assert!(c.poll(ctx(16_700, 200, srf::CHANNEL_MAP_WIDE)).is_none());
        assert_eq!(c.phase(), Phase::WantApply);

        let apply = c.poll(ctx(17_100, 300, srf::CHANNEL_MAP_WIDE)).expect("apply after 300 ms pause");
        assert!(!apply.entering_probe);
        c.on_connected(apply.map, 17_200);
        assert_eq!(c.phase(), Phase::Monitoring);
        // Broadband noise forces BACKOFF_COOLDOWN_MS (300 s) instead of COOLDOWN_MS (180 s).
        assert_eq!(c.cooldown_remaining_ms(17_200), BACKOFF_COOLDOWN_MS);
    }
}
