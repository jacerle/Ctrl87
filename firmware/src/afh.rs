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
/// Bonus (milli-penalty added to 3-channel sets) so 4 channels win unless the 4th channel is noisy.
const FOUR_CH_BONUS: u32 = 15;
/// Events per monitoring window before resetting stale stats (~20 s).
const WINDOW_EVENTS: u16 = 200;
/// Events per wide-band probe (~14.8 s, 4 full 37-event hop cycles).
const PROBE_EVENTS: u16 = 148;
/// Safety bound in case a probe loses link or stalls (ms).
const PROBE_TIMEOUT_MS: u64 = 30_000;
/// Minimum cooldown after a successful switch (ms).
const COOLDOWN_MS: u64 = 180_000;
/// Minimum spacing from `probe_started_ms` (~15 s after a switch) before severe loss or link loss can bypass cooldown.
const EMERGENCY_FLOOR_MS: u64 = 30_000;
/// Longer cooldown when a probe did not find a sufficiently better map (ms).
const BACKOFF_COOLDOWN_MS: u64 = 300_000;
/// Soft penalty (milli-penalty) carried into the next probe for channels that just degraded, so bursty interference
/// that pauses during the 15 s probe does not immediately get re-picked.
const BAD_SLOT_PENALTY: u32 = 120;
/// Typing-idle pause before disconnecting to start a 15 s `wide` probe (ms), so mild probing does not fire mid-typing.
const IDLE_PROBE_MS: u64 = 8_000;
/// Shorter typing-idle pause when the link is severely degraded or lost (ms), so AFH escapes a jammed map promptly.
const IDLE_SEVERE_PROBE_MS: u64 = 1_500;
const MAX_WAIT_SEVERE_PROBE_MS: u64 = 5_000;
/// Consecutive failed events (~400 ms stall) that immediately escalate to a severe probe.
const SEVERE_CONSEC_FAILED: u8 = 4;
/// Preferred typing-idle pause before applying a finished probe's new map (ms).
const IDLE_APPLY_MS: u64 = 1_500;
/// Maximum wait before accepting a shorter pause while leaving `wide` (ms).
const MAX_WAIT_APPLY_MS: u64 = 10_000;
const URGENT_APPLY_MS: u64 = 300;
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
        if self.phase == Phase::WantProbe {
            self.severe_probe = true;
            return;
        }
        if self.phase == Phase::Monitoring
            && (now_ms >= self.cooldown_until_ms
                || now_ms >= self.probe_started_ms.saturating_add(EMERGENCY_FLOOR_MS))
        {
            self.prev_map = self.active_map;
            self.last_bad_mask = 0;
            self.reason = Reason::LinkLost;
            self.severe_probe = true;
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
                let s = self.window[slot];
                let ch_bad = (s.events >= 30
                    && (s.failed as u32 * 20 >= s.events as u32 * 3 || (s.failed >= 3 && s.base_score() >= 300)))
                    || (s.events >= 12 && s.failed >= 6)
                    || s.failed >= 10;

                let (mut tot_ev, mut tot_fail, mut tot_extra, mut bad_mask) = (0u32, 0u32, 0u32, 0u32);
                for (i, st) in self.window.iter().enumerate() {
                    tot_ev += st.events as u32;
                    tot_fail += st.failed as u32;
                    tot_extra += st.extra_tries as u32;
                    if st.failed >= 6 || (st.events >= 30 && st.failed as u32 * 20 >= st.events as u32 * 3) {
                        bad_mask |= 1 << i;
                    }
                }
                let overall_score = (tot_fail * 1000 + tot_extra * 20) / tot_ev.max(1);
                let win_bad = (tot_ev >= 120 && (tot_fail * 10 >= tot_ev || (tot_fail >= 6 && overall_score >= 250)))
                    || tot_fail >= 20;
                let burst_severe = self.consec_failed >= SEVERE_CONSEC_FAILED;

                if ch_bad || win_bad || burst_severe {
                    let severe = burst_severe
                        || (s.failed >= 6 && s.failed as u32 * 5 >= s.events as u32)
                        || (tot_fail >= 12 && tot_fail * 8 >= tot_ev);
                    let can_probe = now_ms >= self.cooldown_until_ms
                        || (severe && now_ms >= self.probe_started_ms.saturating_add(EMERGENCY_FLOOR_MS));
                    if can_probe {
                        self.prev_map = self.active_map;
                        self.last_bad_mask = bad_mask | if ch_bad || burst_severe { 1 << slot } else { 0 };
                        self.reason = if ch_bad {
                            Reason::ChannelDegraded { rf: ev.channel, failed: s.failed, events: s.events }
                        } else if win_bad {
                            Reason::WindowDegraded { failed: tot_fail as u16, events: tot_ev as u16 }
                        } else {
                            Reason::BurstStall { consec: self.consec_failed }
                        };
                        self.severe_probe = severe;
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
                if self.probe_events >= PROBE_EVENTS {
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
        let ready_to_probe = base_ready
            && (self.forced
                || ctx.idle_ms >= IDLE_PROBE_MS
                || (self.severe_probe
                    && (ctx.idle_ms >= IDLE_SEVERE_PROBE_MS
                        || (ctx.now_ms.saturating_sub(self.wait_since_ms) >= MAX_WAIT_SEVERE_PROBE_MS
                            && ctx.idle_ms >= URGENT_APPLY_MS))));
        let ready_to_apply = base_ready
            && (self.forced
                || ctx.idle_ms >= IDLE_APPLY_MS
                || (ctx.now_ms.saturating_sub(self.wait_since_ms) >= MAX_WAIT_APPLY_MS
                    && ctx.idle_ms >= URGENT_APPLY_MS));

        match self.phase {
            Phase::WantProbe if ready_to_probe => {
                self.prev_map = ctx.current_map;
                self.probe = [SlotStats::ZERO; SLOTS];
                self.probe_events = 0;
                self.probe_started_ms = ctx.now_ms;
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
                self.phase = Phase::Monitoring;
                None
            }
            _ => None,
        }
    }

    fn finish_probe(&mut self, now_ms: u64) {
        self.last_probe = self.probe;
        self.has_probe = true;
        let (target, improved, prev_mean, new_mean) = select_channels(&self.probe, self.prev_map, self.last_bad_mask);
        self.target_map = target;
        self.improved = improved;
        self.prev_mean = prev_mean;
        self.new_mean = new_mean;
        self.wait_since_ms = now_ms;
        self.phase = Phase::WantApply;
    }
}

/// Select the optimal 3- or 4-channel well-spaced set (`>= 8 MHz` apart) from probe statistics.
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

    let mut best_obj = u32::MAX;
    let mut best_mask = 0u32;
    let mut best_len = 0u32;

    for a in 0..SLOTS {
        if probe[a].events == 0 {
            continue;
        }
        for b in (a + 2)..SLOTS {
            if probe[b].events == 0 {
                continue;
            }
            let pen_ab = ((b - a == 2) as u32) * 15;
            for c in (b + 2)..SLOTS {
                if probe[c].events == 0 {
                    continue;
                }
                let pen_bc = ((c - b == 2) as u32) * 15;
                let sum3 = eff[a] + eff[b] + eff[c] + pen_ab + pen_bc;
                let obj3 = (sum3 / 3).saturating_add(FOUR_CH_BONUS);
                if obj3 < best_obj {
                    best_obj = obj3;
                    best_mask = (1 << a) | (1 << b) | (1 << c);
                    best_len = 3;
                }
                for d in (c + 2)..SLOTS {
                    if probe[d].events == 0 {
                        continue;
                    }
                    let pen_cd = ((d - c == 2) as u32) * 15;
                    let obj4 = (eff[a] + eff[b] + eff[c] + eff[d] + pen_ab + pen_bc + pen_cd) / 4;
                    if obj4 < best_obj || (obj4 == best_obj && best_len != 4) {
                        best_obj = obj4;
                        best_mask = (1 << a) | (1 << b) | (1 << c) | (1 << d);
                        best_len = 4;
                    }
                }
            }
        }
    }

    if best_len == 0 {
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
    fn mild_retries_without_three_failures_do_not_probe() {
        let map = slots_to_map((1 << 1) | (1 << 3) | (1 << 6) | (1 << 12)); // ch 12, 20, 32, 56
        let mut c = Controller::new(map);
        // 1 failure + 29 high-retry successes on ch 12 -> high base_score, but failed < 3 must not probe.
        c.on_event(EventOutcome { channel: 12, ok: false, tries: 96 }, 1_000);
        for i in 1..30 {
            c.on_event(EventOutcome { channel: 12, ok: true, tries: 20 }, 1_000 + i * 100);
        }
        assert_eq!(c.phase(), Phase::Monitoring);
        assert!(c.poll(ctx(20_000, 10_000, map)).is_none());
    }

    #[test]
    fn mild_degradation_waits_for_eight_second_idle() {
        let map = slots_to_map((1 << 1) | (1 << 3) | (1 << 6) | (1 << 12));
        let mut c = Controller::new(map);
        // 5/30 non-consecutive failures on ch 12 (16.7% >= 15%, < 20% severe) -> mild WantProbe.
        for i in 0..30 {
            let ok = i % 6 != 0;
            c.on_event(EventOutcome { channel: 12, ok, tries: if ok { 1 } else { 96 } }, 1_000 + i * 100);
        }
        assert_eq!(c.phase(), Phase::WantProbe);
        assert!(c.poll(ctx(5_000, 1_500, map)).is_none(), "mild probe must not fire at 1.5 s idle");
        assert!(c.poll(ctx(10_000, 7_999, map)).is_none(), "mild probe must wait full 8 s idle");
        let act = c.poll(ctx(10_001, 8_000, map)).expect("expected probe start");
        assert!(act.entering_probe);
        assert_eq!(act.map, srf::CHANNEL_MAP_WIDE);
    }

    #[test]
    fn severe_degradation_escapes_after_short_idle_or_max_wait() {
        let map = slots_to_map((1 << 2) | (1 << 8) | (1 << 11) | (1 << 14)); // 16 40 52 64
        let mut c = Controller::new(map);
        // 6/12 failures on ch 16 -> fast-fail AND severe (50% >= 20%).
        for i in 0..12 {
            let ok = i >= 6;
            c.on_event(EventOutcome { channel: 16, ok, tries: if ok { 1 } else { 96 } }, 1_000 + i * 100);
        }
        assert_eq!(c.phase(), Phase::WantProbe);
        assert!(c.poll(ctx(3_000, 500, map)).is_none(), "waits 1.5 s idle initially");
        // After 5 s waiting, even a 300 ms typing gap triggers escape.
        let act = c.poll(ctx(7_500, 300, map)).expect("expected urgent severe probe");
        assert!(act.entering_probe);
        assert_eq!(act.map, srf::CHANNEL_MAP_WIDE);

        // Fresh controller: 1.5 s idle triggers immediately without waiting 5 s.
        let mut c2 = Controller::new(map);
        for i in 0..12 {
            let ok = i >= 6;
            c2.on_event(EventOutcome { channel: 16, ok, tries: if ok { 1 } else { 96 } }, 1_000 + i * 100);
        }
        let act2 = c2.poll(ctx(3_000, 1_500, map)).expect("expected 1.5 s severe probe");
        assert!(act2.entering_probe);
        assert_eq!(act2.map, srf::CHANNEL_MAP_WIDE);
    }

    #[test]
    fn link_lost_upgrades_pending_probe_to_severe_escape() {
        let map = slots_to_map((1 << 1) | (1 << 3) | (1 << 6) | (1 << 12));
        let mut c = Controller::new(map);
        for i in 0..30 {
            let ok = i % 6 != 0;
            c.on_event(EventOutcome { channel: 12, ok, tries: if ok { 1 } else { 96 } }, 1_000 + i * 100);
        }
        assert_eq!(c.phase(), Phase::WantProbe);
        assert!(c.poll(ctx(4_500, 1_500, map)).is_none());
        c.on_link_lost(4_600);
        let act = c.poll(ctx(4_700, 1_500, map)).expect("link loss must upgrade to severe escape");
        assert!(act.entering_probe);
        assert_eq!(act.map, srf::CHANNEL_MAP_WIDE);
    }

    #[test]
    fn consecutive_failures_trigger_severe_escape() {
        let map = slots_to_map((1 << 1) | (1 << 4) | (1 << 7) | (1 << 14)); // 12 24 36 64
        let mut c = Controller::new(map);
        for (i, ch) in [12u8, 24, 36, 64].into_iter().enumerate() {
            c.on_event(EventOutcome { channel: ch, ok: false, tries: 96 }, 1_000 + i as u64 * 100);
        }
        assert_eq!(c.phase(), Phase::WantProbe);
        let act = c.poll(ctx(2_000, 1_500, map)).expect("4 consecutive failures must trigger severe escape");
        assert!(act.entering_probe);
        assert_eq!(act.map, srf::CHANNEL_MAP_WIDE);
        assert_eq!(act.reason, Reason::BurstStall { consec: 4 });
    }

    #[test]
    fn consecutive_failures_upgrade_mild_want_probe_to_severe() {
        let map = slots_to_map((1 << 1) | (1 << 4) | (1 << 7) | (1 << 14));
        let mut c = Controller::new(map);
        for i in 0..30 {
            let ok = i % 6 != 0;
            c.on_event(EventOutcome { channel: 64, ok, tries: if ok { 1 } else { 96 } }, 1_000 + i * 100);
        }
        assert_eq!(c.phase(), Phase::WantProbe);
        assert!(c.poll(ctx(4_500, 1_500, map)).is_none());
        for (i, ch) in [12u8, 24, 36, 64].into_iter().enumerate() {
            c.on_event(EventOutcome { channel: ch, ok: false, tries: 96 }, 5_000 + i as u64 * 100);
        }
        let act = c.poll(ctx(5_500, 1_500, map)).expect("burst stall must upgrade mild WantProbe to severe");
        assert!(act.entering_probe);
        assert_eq!(act.map, srf::CHANNEL_MAP_WIDE);
    }

    #[test]
    fn aborted_switch_returns_to_want_probe_and_want_apply() {
        let map = slots_to_map((1 << 1) | (1 << 4) | (1 << 7) | (1 << 14));
        let mut c = Controller::new(map);
        c.on_link_lost(1_000);
        let act = c.poll(ctx(2_500, 1_500, map)).expect("start probe");
        assert!(act.entering_probe);
        assert_eq!(c.phase(), Phase::EnteringProbe);
        // Simulate switch_channel_map aborting (connected=true, switching=false): returns to WantProbe.
        assert!(c.poll(ctx(2_900, 100, map)).is_none());
        assert_eq!(c.phase(), Phase::WantProbe);
        // Retries cleanly on the next idle pause.
        let retry = c.poll(ctx(4_500, 1_500, map)).expect("retry probe after abort");
        assert!(retry.entering_probe);
        assert_eq!(c.phase(), Phase::EnteringProbe);
        c.on_connected(srf::CHANNEL_MAP_WIDE, 5_000);
        for i in 0..PROBE_EVENTS {
            let slot = (i as usize) % SLOTS;
            let ok = matches!(slot, 0 | 2 | 16);
            c.on_event(EventOutcome { channel: slot_to_rf(slot), ok, tries: if ok { 1 } else { 96 } }, 5_500 + i as u64 * 100);
        }
        let apply = c.poll(ctx(22_000, 1_500, srf::CHANNEL_MAP_WIDE)).expect("apply map");
        assert!(!apply.entering_probe);
        assert_eq!(c.phase(), Phase::Applying);
        // Simulate apply switch aborting: returns to WantApply and retries cleanly.
        assert!(c.poll(ctx(22_400, 100, srf::CHANNEL_MAP_WIDE)).is_none());
        assert_eq!(c.phase(), Phase::WantApply);
        let apply_retry = c.poll(ctx(24_000, 1_500, srf::CHANNEL_MAP_WIDE)).expect("retry apply after abort");
        assert!(!apply_retry.entering_probe);
    }

    #[test]
    fn probe_selects_clean_map_and_applies_promptly() {
        let bad_map = slots_to_map((1 << 2) | (1 << 8) | (1 << 11) | (1 << 14));
        let mut c = Controller::new(bad_map);
        c.on_link_lost(1_000);
        let start = c.poll(ctx(2_500, 1_500, bad_map)).expect("severe probe starts after 1.5 s idle");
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
        assert!(c.poll(ctx(19_000, 500, srf::CHANNEL_MAP_WIDE)).is_none());
        let act = c.poll(ctx(20_000, 1_500, srf::CHANNEL_MAP_WIDE)).expect("apply after 1.5 s idle");
        assert!(!act.entering_probe);
        let want = slots_to_map((1 << 0) | (1 << 3) | (1 << 6) | (1 << 9));
        assert_eq!(act.map, want);
    }
}
