use super::pcr_clock::{packet_pcr, pcr_delta, PCR_HZ};
use crate::packet::{
    find_sync, mpeg2_crc32, pid_from_bytes, single_packet_section, TsPacket, TS_PACKET_SIZE, TS_SYNC_BYTE,
};

/// Estimate a single-program live TS prefix's mux rate, in decimal bits per second.
/// Only bytes *between* advancing PCRs on its PMT-declared PID count. Incomplete
/// tables, multiple programs, clock jumps or too short an interval give no estimate.
#[must_use]
pub fn estimate_live_ts_sample_bitrate(sample: &[u8]) -> Option<u32> {
    let alignment = find_sync(sample, 0..TS_PACKET_SIZE, 5, false)?;
    let mut program = None;
    let mut clock_pid = None;
    let mut first_index = None;
    let mut last = None;
    let mut ticks = 0u64;
    let mut intervals = 0;

    for (index, raw) in sample[alignment..].as_chunks::<TS_PACKET_SIZE>().0.iter().enumerate() {
        if raw[0] != TS_SYNC_BYTE || raw[1] & 0x80 != 0 || raw[3] & 0x30 == 0 {
            return None;
        }
        let packet = TsPacket(raw.as_slice());
        let pid = packet.pid();
        if packet.payload_unit_start() && (pid == 0 || program.is_some_and(|(_, pmt)| pmt == pid)) {
            let payload = packet.payload();
            let section = &payload[single_packet_section(payload)?];
            if mpeg2_crc32(section) != 0 {
                return None;
            }
            if section[5] & 1 == 0 {
                continue; // A next table is not yet in effect.
            }
            if section[6..8] != [0, 0] {
                return None;
            }
            if pid == 0 {
                let next = single_program(section)?;
                if program.replace(next).is_some_and(|previous| previous != next) {
                    return None;
                }
            } else {
                let (number, _) = program?;
                if section[0] != 2 || section.len() < 16 || u16::from_be_bytes([section[3], section[4]]) != number {
                    return None;
                }
                let next = pid_from_bytes(section[8], section[9]);
                if matches!(next, 0 | 0x1fff) || clock_pid.replace(next).is_some_and(|previous| previous != next) {
                    return None;
                }
            }
        }
        if clock_pid != Some(pid) {
            continue;
        }
        // A malformed adaptation length can hide bytes that merely look like a PCR.
        if packet.adaptation_len()? > TS_PACKET_SIZE - 5 {
            return None;
        }
        if packet.discontinuity() {
            return None;
        }
        if !packet.has_pcr() {
            continue;
        }
        let pcr = packet_pcr(packet)?;
        if let Some((_, previous)) = last {
            let delta = pcr_delta(previous, pcr);
            if delta == 0 {
                continue;
            }
            if delta > PCR_HZ {
                return None;
            }
            ticks = ticks.checked_add(delta)?;
            intervals += 1;
        } else {
            first_index = Some(index);
        }
        last = Some((index, pcr));
    }

    if intervals < 2 || ticks < PCR_HZ / 4 {
        return None;
    }
    let packet_count = last?.0.checked_sub(first_index?)?;
    let bits = (packet_count as u128) * (TS_PACKET_SIZE as u128) * 8;
    let bps = (bits * u128::from(PCR_HZ)) / u128::from(ticks);
    u32::try_from(bps).ok().filter(|&bps| bps > 0)
}

fn single_program(section: &[u8]) -> Option<(u16, u16)> {
    if section[0] != 0 {
        return None;
    }
    let (entries, tail) = section[8..section.len() - 4].as_chunks::<4>();
    if !tail.is_empty() {
        return None;
    }
    let mut programs = entries.iter().filter_map(|entry| {
        let number = u16::from_be_bytes([entry[0], entry[1]]);
        (number != 0).then(|| (number, pid_from_bytes(entry[2], entry[3])))
    });
    let (number, pmt) = programs.next()?;
    (pmt != 0 && pmt != 0x1fff && programs.next().is_none()).then_some((number, pmt))
}
