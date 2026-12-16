use super::{
    estimate_live_ts_sample_bitrate,
    pcr_clock::PCR_MODULUS,
    test_support::{pat, pcr_packet, ts, video_pmt, AUDIO_PID, VIDEO_PID},
};

fn append_interval(bytes: &mut Vec<u8>, start: u64) {
    // 100 TS packets over half a second (188 * 100 * 8 / 0.5).
    bytes.extend(pcr_packet(VIDEO_PID, start));
    for _ in 0..99 {
        bytes.extend(ts(0x1fff, false, None, &[]));
    }
}

#[test]
fn mixer_live_sample_uses_same_interval_for_pcr_and_bytes_at_wrap() {
    let first = PCR_MODULUS - 13_500_000;
    let mut sample = [pat(0), video_pmt(0)].concat();
    // Clock on a PID not named by the PMT is not evidence for this program.
    sample.extend(pcr_packet(AUDIO_PID, 900));
    append_interval(&mut sample, first);
    append_interval(&mut sample, 0);
    sample.extend(pcr_packet(VIDEO_PID, 13_500_000));
    sample.extend([0x47; 12]); // partial packet outside the measured interval
    assert_eq!(estimate_live_ts_sample_bitrate(&sample), Some(300_800));
}

#[test]
fn mixer_live_sample_cannot_bridge_discontinuities_or_invent_a_clock() {
    let mut sample = [pat(0), video_pmt(0)].concat();
    append_interval(&mut sample, 0);
    let mut discontinuity = pcr_packet(VIDEO_PID, 0);
    discontinuity[5] = 0x80; // discontinuity without a PCR
    sample.extend(discontinuity);
    append_interval(&mut sample, 13_500_000);
    sample.extend(pcr_packet(VIDEO_PID, 27_000_000));
    assert_eq!(estimate_live_ts_sample_bitrate(&sample), None);
    assert_eq!(estimate_live_ts_sample_bitrate(&[0x47; 4096]), None);
}

#[test]
fn mixer_live_sample_rejects_a_pcr_outside_an_oversized_adaptation_field() {
    let mut sample = [pat(0), video_pmt(0)].concat();
    append_interval(&mut sample, 0);
    // Declared adaptation length larger than the packet: the PCR-looking bytes at
    // offsets 6..12 are outside the field and must not be counted as a timestamp.
    let mut malformed = pcr_packet(VIDEO_PID, 13_500_000);
    malformed[4] = 255;
    sample.extend(malformed);
    append_interval(&mut sample, 27_000_000);
    sample.extend(pcr_packet(VIDEO_PID, 40_500_000));
    assert_eq!(estimate_live_ts_sample_bitrate(&sample), None);
}
