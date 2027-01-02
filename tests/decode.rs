//! Decodes small files and compares the sound.
//!
//! The random files are valid streams with random settings, so that they use every part of a format.

use audio_tracer::objects::Renderer;
use audio_tracer::{
    ac3, ac4, adpcm, adx, ahx, aiff, alac, als, amr, aob, ape, au, bink, brstm, caf, cook, dfpwm,
    dsd, dts, dv, g722, g7231, g728, g729,
    games::{self, GameFile},
    gsm, hca, hcom, ilbc, lc3, ldac, lpcm, mp1, mp2, mp3, musepack, ogg, real, s302m, sbc, shorten,
    smacker, smaf, speex, svx, truehd, tta, vag, voc, vorbis, vox, wav, wavpack, wma, DecodeError,
    Frame, Speaker,
};

type Results = Vec<Result<Frame, DecodeError>>;
type Decode = fn(&[u8]) -> Results;

macro_rules! data {
    ($name:literal) => {
        include_bytes!(concat!("data/", $name))
    };
}

fn decode_ac3(file: &[u8]) -> Results {
    let mut decoder = ac3::Decoder::new();
    ac3::Ac3Reader::new(file).map(|packet| decoder.decode(packet?)).collect()
}

/// The packets of the test files for ALAC. Each one has 4 bytes for its size before it, and the
/// first one is the settings.
fn alac_packets(mut file: &[u8]) -> Vec<&[u8]> {
    let mut packets = Vec::new();
    while let Some((size, rest)) = file.split_first_chunk() {
        let size = u32::from_le_bytes(*size) as usize;
        let (packet, rest) = rest.split_at(size.min(rest.len()));
        packets.push(packet);
        file = rest;
    }
    packets
}

fn decode_alac(file: &[u8]) -> Results {
    let packets = alac_packets(file);
    match packets.first().map(|settings| alac::Decoder::new(settings)) {
        Some(Ok(mut decoder)) => packets[1..].iter().map(|packet| decoder.decode(packet)).collect(),
        Some(Err(error)) => vec![Err(error)],
        None => Vec::new(),
    }
}

fn decode_aob(file: &[u8]) -> Results {
    aob::AobFile::new(file).map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_brstm(file: &[u8]) -> Results {
    brstm::BrstmFile::new(file)
        .map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_game(file: &[u8]) -> Results {
    GameFile::new(file).map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_smaf(file: &[u8]) -> Results {
    smaf::SmafFile::new(file).map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_svx(file: &[u8]) -> Results {
    svx::SvxFile::new(file).map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_vag(file: &[u8]) -> Results {
    vag::VagFile::new(file).map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_voc(file: &[u8]) -> Results {
    voc::VocFile::new(file).map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

/// Each packet has 2 bytes for its size before it.
fn decode_flash(mut file: &[u8]) -> Results {
    let speakers = [Speaker::FrontLeft, Speaker::FrontRight];
    let mut decoder = adpcm::Decoder::new(adpcm::Format::Flash, 22050, &speakers).unwrap();
    let mut frames = Vec::new();
    while let Some((size, rest)) = file.split_first_chunk() {
        let size = usize::from(u16::from_le_bytes(*size));
        let (packet, rest) = rest.split_at(size.min(rest.len()));
        frames.push(decoder.decode(packet));
        file = rest;
    }
    frames
}

fn decode_mp1(file: &[u8]) -> Results {
    let mut decoder = mp1::Decoder::new();
    mp1::Mp1Reader::new(file).map(|packet| decoder.decode(packet?)).collect()
}

fn decode_mp2(file: &[u8]) -> Results {
    let mut decoder = mp2::Decoder::new();
    mp2::Mp2Reader::new(file).map(|packet| decoder.decode(packet?)).collect()
}

fn decode_mp3(file: &[u8]) -> Results {
    mp3::Mp3File::new(file).map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_truehd(file: &[u8]) -> Results {
    let mut decoder = truehd::Decoder::new();
    truehd::TrueHdReader::new(file).map(|packet| decoder.decode(packet?)).collect()
}

fn decode_dts(file: &[u8]) -> Results {
    let mut decoder = dts::Decoder::new();
    dts::DtsReader::new(file).map(|packet| decoder.decode(packet?)).collect()
}

/// The speakers for a room with four of them above.
const ROOM: [Speaker; 12] = {
    use Speaker::*;
    [
        FrontLeft,
        FrontRight,
        FrontCenter,
        LowFrequency,
        BackLeft,
        BackRight,
        SideLeft,
        SideRight,
        TopFrontLeft,
        TopFrontRight,
        TopBackLeft,
        TopBackRight,
    ]
};

/// Turns the objects of frames into channels.
fn render(frames: Results, speakers: &[Speaker]) -> Results {
    let mut renderer = Renderer::new(speakers);
    frames.into_iter().map(|frame| frame.map(|frame| renderer.render(&frame))).collect()
}

fn ac3_objects(file: &[u8]) -> Results {
    let mut decoder = ac3::Decoder::new();
    decoder.set_objects(true);
    ac3::Ac3Reader::new(file).map(|packet| decoder.decode(packet?)).collect()
}

fn truehd_objects(file: &[u8]) -> Results {
    let mut decoder = truehd::Decoder::new();
    decoder.set_objects(true);
    truehd::TrueHdReader::new(file).map(|packet| decoder.decode(packet?)).collect()
}

fn decode_ogg(file: &[u8]) -> Results {
    vorbis::OggFile::new(file).map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_tta(file: &[u8]) -> Results {
    tta::TtaFile::new(file).map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_old_wavpack(file: &[u8]) -> Results {
    match wavpack::OldWavPackFile::new(file) {
        Ok(file) => file.frames().collect(),
        Err(error) => vec![Err(error)],
    }
}

fn decode_old_hybrid(correction: &[u8]) -> Results {
    let file = data!("random-3-hybrid.wv");
    wavpack::OldWavPackFile::with_correction(file, correction).unwrap().frames().collect()
}

fn decode_wavpack(file: &[u8]) -> Results {
    let mut decoder = wavpack::Decoder::new();
    wavpack::WavPackReader::new(file).map(|packet| decoder.decode(packet?)).collect()
}

/// Decodes a WavPack file with a loss together with its correction file.
fn decode_corrected(file: &[u8], correction: &[u8]) -> Results {
    let mut decoder = wavpack::Decoder::new();
    let corrections = wavpack::WavPackReader::new(correction);
    wavpack::WavPackReader::new(file)
        .zip(corrections)
        .map(|(packet, correction)| decoder.decode_with_correction(packet?, correction?))
        .collect()
}

fn decode_with_damaged_correction(correction: &[u8]) -> Results {
    decode_corrected(data!("random-lossy.wv"), correction)
}

fn decode_ape(file: &[u8]) -> Results {
    ape::ApeFile::new(file).map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_wav(file: &[u8]) -> Results {
    let decode = || Ok(wav::WavFile::new(file)?.frames().collect());
    decode().unwrap_or_else(|error| vec![Err(error)])
}

fn decode_real(file: &[u8]) -> Results {
    match real::RealFile::new(file) {
        Ok(file) => file.frames().collect(),
        Err(error) => vec![Err(error)],
    }
}

fn decode_aiff(file: &[u8]) -> Results {
    let decode = || Ok(aiff::AiffFile::new(file)?.frames().collect());
    decode().unwrap_or_else(|error| vec![Err(error)])
}

fn decode_au(file: &[u8]) -> Results {
    let decode = || Ok(au::AuFile::new(file)?.frames().collect());
    decode().unwrap_or_else(|error| vec![Err(error)])
}

fn decode_caf(file: &[u8]) -> Results {
    let decode = || Ok(caf::CafFile::new(file)?.frames().collect());
    decode().unwrap_or_else(|error| vec![Err(error)])
}

fn decode_dsd(file: &[u8]) -> Results {
    dsd::DsdFile::new(file).map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_musepack(file: &[u8]) -> Results {
    let file = musepack::MpcFile::new(file);
    file.map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_wma(file: &[u8]) -> Results {
    let file = wma::WmaFile::new(file);
    file.map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_xma(file: &[u8]) -> Results {
    wma::XmaFile::new(file).map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_hcom(file: &[u8]) -> Results {
    hcom::HcomFile::new(file).map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_ac4(file: &[u8]) -> Results {
    ac4::Ac4File::new(file).map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_ahx(file: &[u8]) -> Results {
    ahx::AhxFile::new(file).map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_als(file: &[u8]) -> Results {
    als::AlsFile::new(file).map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_dfpwm(file: &[u8]) -> Results {
    dfpwm::DfpwmFile::new(file).frames().collect()
}

/// The first two bytes of each packet tell its size.
fn decode_s302m(mut file: &[u8]) -> Results {
    let mut frames = Vec::new();
    while let [a, b, ..] = *file {
        let size = file.len().min(4 + usize::from(u16::from_be_bytes([a, b])));
        frames.push(s302m::decode(&file[..size]));
        file = &file[size..];
    }
    frames
}

fn decode_g722(file: &[u8]) -> Results {
    g722::G722File::new(file).frames().collect()
}

fn decode_gsm(file: &[u8]) -> Results {
    gsm::GsmFile::new(file).map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

/// Decodes both sounds, if there are two.
fn decode_dv(file: &[u8]) -> Results {
    let decoders = [dv::Decoder::new(), dv::Decoder::for_second_sound()];
    let decode =
        |decoder: dv::Decoder| dv::DvReader::new(file).map(move |frame| decoder.decode(frame?));
    let has_second = decode(decoders[1].clone()).any(|frame| frame.is_ok());
    decoders.into_iter().take(1 + usize::from(has_second)).flat_map(decode).collect()
}

fn decode_ldac(file: &[u8]) -> Results {
    let mut decoder = ldac::Decoder::new();
    ldac::LdacReader::new(file).map(|packet| decoder.decode(packet?)).collect()
}

fn decode_sbc(file: &[u8]) -> Results {
    let mut decoder = sbc::Decoder::new();
    sbc::SbcReader::new(file).map(|packet| decoder.decode(packet?)).collect()
}

fn decode_bink(file: &[u8]) -> Results {
    bink::BinkFile::new(file).map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_smacker(file: &[u8]) -> Results {
    let file = smacker::SmackerFile::new(file);
    file.map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_shorten(file: &[u8]) -> Results {
    let file = shorten::ShortenFile::new(file);
    file.map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_adx(file: &[u8]) -> Results {
    let decode = || Ok(adx::AdxFile::new(file)?.frames().collect());
    decode().unwrap_or_else(|error| vec![Err(error)])
}

fn decode_hca(file: &[u8]) -> Results {
    hca::HcaFile::new(file).map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_encrypted_hca(file: &[u8]) -> Results {
    let file = hca::HcaFile::with_key(file, 20_270_102);
    file.map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_amr(file: &[u8]) -> Results {
    let Ok(reader) = amr::AmrReader::new(file) else { return vec![] };
    let mut decoder = amr::Decoder::new(reader.band());
    reader.map(|packet| decoder.decode(packet?)).collect()
}

fn decode_speex(file: &[u8]) -> Results {
    let file = speex::SpeexFile::new(file);
    file.map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

/// Takes the file for packets, as damage would not get past the checksums of Ogg.
fn decode_speex_pieces(file: &[u8]) -> Results {
    let mut decoder = speex::Decoder::new(speex::Band::UltraWide);
    file.chunks(150).map(|packet| decoder.decode(packet)).collect()
}

fn decode_g728(file: &[u8]) -> Results {
    let mut decoder = g728::Decoder::new();
    file.chunks(25).map(|packet| decoder.decode(packet)).collect()
}

/// The size of each packet is in its first bits.
fn decode_g7231(mut file: &[u8]) -> Results {
    let mut decoder = g7231::Decoder::new();
    let mut frames = Vec::new();
    while let Some(first) = file.first() {
        let size = [24, 20, 4, 1][usize::from(first & 3)].min(file.len());
        let (packet, rest) = file.split_at(size);
        frames.push(decoder.decode(packet));
        if frames.last().is_some_and(|frame| frame.is_err()) {
            decoder.conceal();
        }
        file = rest;
    }
    frames
}

fn decode_g729(file: &[u8]) -> Results {
    g729::G729File::new(file).frames().collect()
}

/// Packets with their sizes before them. 255 is for a lost one.
fn decode_g729_pauses(file: &[u8]) -> Results {
    let mut decoder = g729::Decoder::new();
    let mut frames = Vec::new();
    let mut rest = file;
    while let Some((&size, next)) = rest.split_first() {
        if size == 255 {
            rest = next;
            frames.push(Ok(decoder.conceal()));
        } else {
            let (packet, next) = next.split_at(next.len().min(size.into()));
            rest = next;
            frames.push(decoder.decode(packet));
        }
    }
    frames
}

fn decode_lc3(file: &[u8]) -> Results {
    lc3::Lc3File::new(file).map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

fn decode_ilbc(file: &[u8]) -> Results {
    ilbc::IlbcFile::new(file).map_or_else(|error| vec![Err(error)], |file| file.frames().collect())
}

/// The files for the tests with damage.
const FILES: &[(Decode, &[u8])] = &[
    (decode_ac3, data!("random-stereo.ac3")),
    (decode_ac3, data!("random-surround.ac3")),
    (decode_ac3, data!("tones.ac3")),
    (decode_ac3, data!("random-mono.eac3")),
    (decode_ac3, data!("random-stereo.eac3")),
    (decode_ac3, data!("random-surround.eac3")),
    (decode_ac3, data!("random-7.1.eac3")),
    (decode_ac3, data!("tones.eac3")),
    (decode_dts, data!("random-stereo.dts")),
    (decode_dts, data!("random-surround.dts")),
    (decode_dts, data!("random-exact.dts")),
    (decode_dts, data!("tones.dts")),
    (decode_ogg, data!("stereo.ogg")),
    (decode_ogg, data!("tones.ogg")),
    (decode_dts, data!("random-lossless.dts")),
    (decode_dts, data!("random-lossless-96.dts")),
    (decode_dts, data!("random-lossless-192.dts")),
    (decode_dts, data!("back-center.dts")),
    (decode_dts, data!("back-center-lossless.dts")),
    (decode_alac, data!("random-stereo.alac")),
    (decode_alac, data!("tones.alac")),
    (decode_mp1, data!("random-stereo.mp1")),
    (decode_mp1, data!("random-mono.mp1")),
    (decode_mp2, data!("random-stereo.mp2")),
    (decode_mp2, data!("random-mono.mp2")),
    (decode_truehd, data!("random-7.1.thd")),
    (decode_truehd, data!("random-5.1.mlp")),
    (decode_truehd, data!("tones.thd")),
    (decode_tta, data!("random-stereo.tta")),
    (decode_tta, data!("random-7.1.tta")),
    (decode_tta, data!("tones.tta")),
    (decode_old_wavpack, data!("random-2.wv")),
    (decode_old_wavpack, data!("random-3-24-bit.wv")),
    (decode_old_wavpack, data!("random-3-extreme.wv")),
    (decode_old_wavpack, data!("random-3-hybrid.wv")),
    (decode_old_hybrid, data!("random-3-hybrid.wvc")),
    (decode_wavpack, data!("random-stereo.wv")),
    (decode_wavpack, data!("random-5.1.wv")),
    (decode_wavpack, data!("random-float.wv")),
    (decode_wavpack, data!("random-32-bit.wv")),
    (decode_wavpack, data!("random-lossy.wv")),
    (decode_with_damaged_correction, data!("random-lossy.wvc")),
    (decode_wavpack, data!("tones.wv")),
    (decode_wavpack, data!("tones-dsd.wv")),
    (decode_ape, data!("version-3.80-normal.ape")),
    (decode_ape, data!("version-3.81-high.ape")),
    (decode_ape, data!("version-3.85-high.ape")),
    (decode_ape, data!("version-3.91-extra-high.ape")),
    (decode_ape, data!("version-3.95-high.ape")),
    (decode_ape, data!("version-3.99-fast.ape")),
    (decode_ape, data!("version-3.99-insane.ape")),
    (decode_ape, data!("random-5.1.ape")),
    (decode_ape, data!("random-32-bit.ape")),
    (decode_aiff, data!("random-stereo.aiff")),
    (decode_aiff, data!("random-mono.aiff")),
    (decode_au, data!("random-stereo.au")),
    (decode_caf, data!("random-stereo.caf")),
    (decode_caf, data!("random-5.1.caf")),
    (decode_wav, data!("random-stereo.w64")),
    (decode_wav, data!("random-stereo-ms.wav")),
    (decode_wav, data!("random-stereo-ima.wav")),
    (decode_wav, data!("random-3-bit-ima.wav")),
    (decode_aiff, data!("random-stereo-ima.aiff")),
    (decode_caf, data!("random-stereo-ima.caf")),
    (decode_dsd, data!("random.dsf")),
    (decode_dsd, data!("random-dst.dff")),
    (decode_musepack, data!("random-5.mpc")),
    (decode_musepack, data!("random-6.mpc")),
    (decode_musepack, data!("random-7.mpc")),
    (decode_musepack, data!("random-8.mpc")),
    (decode_wma, data!("tones-1.wma")),
    (decode_wma, data!("tones-2.wma")),
    (decode_wma, data!("tones-noise.wma")),
    (decode_wma, data!("random-filter.wma")),
    (decode_wma, data!("random-stereo-pro.wma")),
    (decode_wma, data!("random-5.1-pro.wma")),
    (decode_wma, data!("random-stereo-lossless.wma")),
    (decode_wma, data!("random-3.0-lossless.wma")),
    (decode_xma, data!("random-stereo.xma")),
    (decode_xma, data!("random-3.0.xma")),
    (decode_xma, data!("tones-2.xwma")),
    (|file| render(ac3_objects(file), &ROOM), data!("objects-5.1.eac3")),
    (|file| render(ac3_objects(file), &ROOM), data!("objects-7.1.eac3")),
    (|file| render(truehd_objects(file), &ROOM), data!("objects.thd")),
    (decode_mp3, data!("random-stereo.mp3")),
    (decode_mp3, data!("random-mono.mp3")),
    (decode_mp3, data!("stereo_44100.mp3")),
    (decode_mp3, data!("joint_48000.mp3")),
    (decode_mp3, data!("mono_8000.mp3")),
    (decode_au, data!("tones-3-bit.au")),
    (decode_au, data!("tones-4-bit.au")),
    (decode_g722, data!("random-mono.g722")),
    (decode_dfpwm, data!("random.dfpwm")),
    (decode_ahx, data!("sweep.ahx")),
    (decode_als, data!("random-stereo.als.mp4")),
    (decode_als, data!("random-chances.als.mp4")),
    (decode_als, data!("random-5.0.als.mp4")),
    (decode_als, data!("random-float.als.mp4")),
    (decode_s302m, data!("random.s302m")),
    (decode_aiff, data!("random-mace-3.aifc")),
    (decode_aiff, data!("random-mace-6.aifc")),
    (decode_gsm, data!("random-mono.gsm")),
    (decode_wav, data!("random-gsm.wav")),
    (decode_wav, data!("tones-msn-gsm.wav")),
    (decode_dv, data!("random-pal.dv")),
    (decode_dv, data!("random-ntsc-12-bit.dv")),
    (decode_ldac, data!("tones-stereo.ldac")),
    (decode_ldac, data!("tones-dual.ldac")),
    (decode_ldac, data!("tones-mono.ldac")),
    (decode_sbc, data!("random-stereo.sbc")),
    (decode_sbc, data!("random-dual.sbc")),
    (decode_sbc, data!("tones-calls.sbc")),
    (decode_adx, data!("random-stereo.adx")),
    (decode_hca, data!("random-stereo.hca")),
    (decode_hca, data!("random-5.1.hca")),
    (decode_encrypted_hca, data!("tones-encrypted.hca")),
    (decode_bink, data!("random-stereo-dct.bik")),
    (decode_bink, data!("random-stereo-rdft.bik")),
    (decode_bink, data!("random-mono-old.bik")),
    (decode_speex, data!("random-narrow.spx")),
    (decode_speex_pieces, data!("random-narrow.spx")),
    (decode_speex_pieces, data!("random-ultra-wide.spx")),
    (decode_speex, data!("random-wide.spx")),
    (decode_speex, data!("random-ultra-wide.spx")),
    (decode_speex, data!("tones.spx")),
    (decode_smacker, data!("random-stereo.smk")),
    (decode_smacker, data!("random-mono.smk")),
    (decode_amr, data!("tones.amr")),
    (decode_amr, data!("tones.awb")),
    (decode_real, data!("random-mono.rm")),
    (decode_real, data!("random-stereo.rm")),
    (decode_real, data!("random-surround.rm")),
    (decode_g728, data!("random.g728")),
    (decode_g7231, data!("random.g7231")),
    (decode_g7231, data!("random-pauses.g7231")),
    (decode_g729, data!("random.g729")),
    (decode_g729_pauses, data!("random-pauses.g729p")),
    (decode_ilbc, data!("random-20.lbc")),
    (decode_ilbc, data!("random-30.lbc")),
    (decode_lc3, data!("tones-2.5ms.lc3")),
    (decode_lc3, data!("tones-5ms.lc3")),
    (decode_lc3, data!("tones-7.5ms.lc3")),
    (decode_lc3, data!("tones-10ms.lc3")),
    (decode_lc3, data!("tones-wide.lc3")),
    (decode_lc3, data!("tones-high.lc3")),
    (decode_wav, data!("random-stereo.at9")),
    (decode_wav, data!("random-mono.at9")),
    (decode_wav, data!("random-5.1.at9")),
    (decode_wav, data!("random-96-khz.at9")),
    (decode_shorten, data!("random-stereo.shn")),
    (decode_shorten, data!("random-mono.shn")),
    (decode_wav, data!("random-yamaha.wav")),
    (decode_wav, data!("random-oki.wav")),
    (decode_wav, data!("random-creative.wav")),
    (decode_wav, data!("random-dk4.wav")),
    (decode_wav, data!("random-dk3.wav")),
    (decode_aiff, data!("random-sdx2.aifc")),
    (decode_aob, data!("random-5.1.aob")),
    (decode_mp2, data!("noise-free-format.mp2")),
    (decode_dts, data!("wide.dts")),
    (decode_dts, data!("wide-7.1.dts")),
    (decode_dts, data!("detail-7.1.dts")),
    (decode_vag, data!("random.vag")),
    (decode_brstm, data!("random-stereo.brstm")),
    (decode_game, data!("random-ima.aud")),
    (decode_game, data!("random-packed.aud")),
    (decode_game, data!("random-8bit.sol")),
    (decode_game, data!("random-old.sol")),
    (decode_game, data!("random-16bit.sol")),
    (decode_game, data!("random-tracks.str")),
    (decode_game, data!("random-maxis.xa")),
    (decode_game, data!("random-stereo.roq")),
    (decode_game, data!("random-mono.roq")),
    (decode_game, data!("random-stereo.mve")),
    (decode_game, data!("random-stereo.thp")),
    (decode_game, data!("random.tun")),
    (decode_game, data!("random-alp.pcm")),
    (decode_game, data!("random.apm")),
    (decode_game, data!("random.apc")),
    (decode_game, data!("random-stereo.kvag")),
    (decode_game, data!("random-mono.iss")),
    (decode_game, data!("random-stereo.iss")),
    (decode_game, data!("random.smjpeg")),
    (decode_game, data!("random-radp.rsd")),
    (decode_game, data!("random-tracks.4xm")),
    (decode_game, data!("random-stereo.asf")),
    (decode_game, data!("random.ast")),
    (decode_game, data!("random-dtk.adp")),
    (decode_game, data!("random-stereo.bnk")),
    (decode_game, data!("random-stereo.vqa")),
    (decode_game, data!("random-old.dct")),
    (decode_game, data!("random-blocks.mad")),
    (decode_game, data!("random-blocks.vp6")),
    (decode_game, data!("random-split.mad")),
    (decode_game, data!("random-eacs.tgv")),
    (decode_game, data!("random-mulaw.tgq")),
    (decode_game, data!("random-sead.tgv")),
    (decode_game, data!("random-stereo.cdata")),
    (decode_game, data!("random-stereo.vmd")),
    (decode_game, data!("random-mono.vmd")),
    (decode_game, data!("random-stereo.gdv")),
    (decode_game, data!("random.avi")),
    (decode_game, data!("random.bmv")),
    (decode_game, data!("random.paf")),
    (decode_game, data!("random.rl2")),
    (decode_game, data!("random.vb")),
    (decode_game, data!("random-wc3.mve")),
    (decode_game, data!("random-stereo.znm")),
    (decode_game, data!("random-stereo.acm")),
    (decode_hcom, data!("random.hcom")),
    (decode_brstm, data!("random-stereo.bcstm")),
    (decode_brstm, data!("random-stereo.bfstm")),
    (decode_svx, data!("random-fibonacci.8svx")),
    (decode_voc, data!("random.voc")),
    (decode_smaf, data!("random.mmf")),
    (decode_flash, data!("random-flash.adpcm")),
    (decode_ac4, data!("random-stereo.ac4")),
    (decode_ac4, data!("random-stereo.ac4.mp4")),
    (decode_ac4, data!("random-5.1.ac4")),
    (decode_ac4, data!("random-7.1.ac4")),
    (decode_ac4, data!("random-tops.ac4")),
    (decode_ac4, data!("random-7.1.4.ac4")),
    (decode_ac4, data!("random-9.1.4.ac4")),
    (decode_ac4, data!("random-halves.ac4")),
    (decode_ac4, data!("random-mono.ac4")),
];

/// Compares with what FFmpeg made, or with the sound before it was compressed. The limit is for the
/// loudest sample.
fn check(frames: Results, expected: &[u8], limit: f32) {
    let samples: Vec<f32> =
        frames.into_iter().flat_map(|frame| frame.unwrap().to_interleaved()).collect();
    let expected: Vec<f32> =
        expected.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
    assert_eq!(samples.len(), expected.len());
    let loudest = expected.iter().fold(0.0f32, |loudest, sample| loudest.max(sample.abs()));
    for (i, (a, b)) in samples.iter().zip(&expected).enumerate() {
        assert!((a - b).abs() <= limit * loudest, "sample {i} is {a} and not {b}");
    }
}

#[test]
fn ac3() {
    check(decode_ac3(data!("random-stereo.ac3")), data!("random-stereo.ac3.f32"), 1e-5);
    check(decode_ac3(data!("random-surround.ac3")), data!("random-surround.ac3.f32"), 1e-5);
}

#[test]
fn ac4() {
    check(decode_ac4(data!("random-stereo.ac4")), data!("random-stereo.ac4.f32"), 1e-4);
    check(decode_ac4(data!("random-stereo.ac4.mp4")), data!("random-stereo.ac4.f32"), 1e-4);
    check(decode_ac4(data!("random-5.1.ac4")), data!("random-5.1.ac4.f32"), 1e-4);
    check(decode_ac4(data!("random-7.1.4.ac4")), data!("random-7.1.4.ac4.f32"), 1e-4);
    // The sound is the same if two packets hold one, and if a packet holds four.
    check(decode_ac4(data!("random-halves.ac4")), data!("random-halves.ac4.f32"), 1e-4);
    check(decode_ac4(data!("random-mono.ac4")), data!("random-mono.ac4.f32"), 1e-4);
}

#[test]
fn ac4_speakers() {
    use Speaker::*;
    let speakers = |file: &[u8]| ac4::Ac4File::new(file).unwrap().speakers().to_vec();
    let surround = [
        FrontLeft,
        FrontRight,
        FrontCenter,
        LowFrequency,
        BackLeft,
        BackRight,
        SideLeft,
        SideRight,
    ];
    assert_eq!(speakers(data!("random-mono.ac4")), [FrontCenter]);
    assert_eq!(speakers(data!("random-7.1.ac4")), surround);
    let tops = [TopFrontLeft, TopFrontRight, TopBackLeft, TopBackRight];
    assert_eq!(speakers(data!("random-7.1.4.ac4")), [&surround[..], &tops].concat());
    let files: [&[u8]; 3] =
        [data!("random-7.1.ac4"), data!("random-tops.ac4"), data!("random-9.1.4.ac4")];
    for file in files {
        let file = ac4::Ac4File::new(file).unwrap();
        assert_eq!(file.sample_rate(), 48000);
        for frame in file.frames() {
            assert_eq!(frame.unwrap().speakers(), file.speakers());
        }
    }
}

#[test]
fn ac4_with_a_wrong_checksum() {
    let mut file = data!("random-stereo.ac4").to_vec();
    file[100] ^= 1;
    let packets: Vec<_> = ac4::Ac4Reader::new(&file).collect();
    assert_eq!(packets.len(), 8);
    assert!(packets[0].is_err() && packets[1..].iter().all(Result::is_ok));
}

#[test]
fn eac3() {
    check(decode_ac3(data!("random-mono.eac3")), data!("random-mono.eac3.f32"), 1e-5);
    check(decode_ac3(data!("random-surround.eac3")), data!("random-surround.eac3.f32"), 1e-5);
    // FFmpeg rounds more in the parts that these two use.
    check(decode_ac3(data!("random-stereo.eac3")), data!("random-stereo.eac3.f32"), 5e-4);
    check(decode_ac3(data!("random-7.1.eac3")), data!("random-7.1.eac3.f32"), 2e-3);
}

#[test]
fn dts() {
    check(decode_dts(data!("random-stereo.dts")), data!("random-stereo.dts.f32"), 1e-4);
    check(decode_dts(data!("random-surround.dts")), data!("random-surround.dts.f32"), 1e-4);
    // The filter of FFmpeg is a bit different from the one in the standard.
    check(decode_dts(data!("random-exact.dts")), data!("random-exact.dts.f32"), 5e-4);
}

#[test]
fn dts_hd_with_a_loss() {
    // These are the starts of real files. The reference is the third frame from the decoder dcadec,
    // as there is silence before
    let third = |file| decode_dts(file).split_off(2);
    check(third(data!("wide.dts")), data!("wide.dts.f32"), 1e-5);
    // It rounds the numbers for mixing
    check(third(data!("wide-7.1.dts")), data!("wide-7.1.dts.f32"), 1e-4);
    check(third(data!("detail-7.1.dts")), data!("detail-7.1.dts.f32"), 1e-4);

    // Without the extensions, and after a change back, there is the normal sound
    let packet = data!("wide-7.1.dts");
    let mut decoder = dts::Decoder::new();
    assert_eq!(decoder.decode(&packet[..5120]).unwrap().sample_rate(), 96000);
    let frame = decoder.decode(&packet[..2012]).unwrap();
    assert_eq!((frame.sample_rate(), frame.speakers().len()), (48000, 6));
}

#[test]
fn lossless_dts() {
    // FFmpeg leaves out the lossless part of the first packet.
    let after_first = |file| decode_dts(file).split_off(1);
    check(after_first(data!("random-lossless.dts")), data!("random-lossless.dts.f32"), 0.0);
    // These two are the difference to a normal frame with 48 kHz.
    let (file, expected) = (data!("random-lossless-96.dts"), data!("random-lossless-96.dts.f32"));
    check(after_first(file), expected, 0.0);
    let (file, expected) = (data!("random-lossless-192.dts"), data!("random-lossless-192.dts.f32"));
    check(after_first(file), expected, 0.0);
}

#[test]
fn dts_with_a_back_center() {
    check(decode_dts(data!("back-center.dts")), data!("back-center.dts.f32"), 1e-5);
    let frames = decode_dts(data!("back-center-lossless.dts")).split_off(1);
    assert_eq!(frames[0].as_ref().unwrap().speakers()[4], Speaker::BackCenter);
    check(frames, data!("back-center-lossless.dts.f32"), 0.0);
}

#[test]
fn alac() {
    // This comparison is with the decoder of Apple.
    check(decode_alac(data!("random-stereo.alac")), data!("random-stereo.alac.f32"), 0.0);
}

#[test]
fn ahx() {
    check(decode_ahx(data!("sweep.ahx")), data!("sweep.ahx.f32"), 1e-5);
}

#[test]
fn als() {
    check(decode_als(data!("random-stereo.als.mp4")), data!("random-stereo.als.mp4.f32"), 0.0);
    check(decode_als(data!("random-chances.als.mp4")), data!("random-chances.als.mp4.f32"), 0.0);
    check(decode_als(data!("random-5.0.als.mp4")), data!("random-5.0.als.mp4.f32"), 0.0);
    check(decode_als(data!("random-float.als.mp4")), data!("random-float.als.mp4.f32"), 0.0);

    // The same without MP4 around it: the settings, and then the packet
    let file = data!("random-stereo.als.mp4");
    let start = file.windows(4).position(|name| name == b"ALS\0").unwrap();
    let settings = &file[start..][..30];
    let packet = file.windows(4).position(|name| name == b"mdat").unwrap() + 4;
    let plain = [settings, &file[packet..]].concat();
    check(decode_als(&plain), data!("random-stereo.als.mp4.f32"), 0.0);

    let mut decoder = als::Decoder::new(settings).unwrap();
    let mut packet = &file[packet..];
    let frames = std::iter::from_fn(|| {
        Some(decoder.decode(&mut packet)).filter(|frame| !matches!(frame, Ok(f) if f.is_empty()))
    });
    check(frames.collect(), data!("random-stereo.als.mp4.f32"), 0.0);
}

#[test]
fn mace() {
    // FFmpeg keeps only the upper half of each sample
    let limit = 1.0 / 127.0;
    check(decode_aiff(data!("random-mace-3.aifc")), data!("random-mace-3.aifc.f32"), limit);
    check(decode_aiff(data!("random-mace-6.aifc")), data!("random-mace-6.aifc.f32"), limit);
}

#[test]
fn dfpwm() {
    let file = data!("random.dfpwm");
    check(decode_dfpwm(file), data!("random.dfpwm.f32"), 0.0);

    // The same in a WAV file
    let mut wav = b"RIFF\0\0\0\0WAVEfmt \x28\0\0\0\xfe\xff\x01\0\x80\xbb\0\0\x70\x17\0\0".to_vec();
    wav.extend(
        b"\x01\0\x01\0\x16\0\x01\0\x04\0\0\0\x3a\xc1\xfa\x38\x81\x1d\x43\x61\xa4\x0d\xce\x53\xca",
    );
    wav.extend(b"\x60\x7c\xd1data");
    wav.extend((file.len() as u32).to_le_bytes());
    wav.extend(file);
    check(decode_wav(&wav), data!("random.dfpwm.f32"), 0.0);
}

#[test]
fn s302m() {
    check(decode_s302m(data!("random.s302m")), data!("random.s302m.f32"), 0.0);

    // Dolby E with 20 bits starts with these words in place of samples, from the lowest bit on
    let [a, b] = [0x6f872u32, 0x54e1f].map(|word| u64::from(word.reverse_bits() >> 12));
    let mut packet = vec![0, 6, 0, 0x10];
    packet.extend(&(a << 28 | b << 4).to_be_bytes()[2..]);
    assert!(matches!(s302m::decode(&packet), Err(DecodeError::Unsupported(_))));
}

#[test]
fn g722() {
    check(decode_g722(data!("random-mono.g722")), data!("random-mono.g722.f32"), 0.0);
}

#[test]
fn g726() {
    // The sound was made with another program that follows the standard, as FFmpeg rounds differently.
    check(decode_au(data!("tones-3-bit.au")), data!("tones-3-bit.au.f32"), 0.0);
    check(decode_au(data!("tones-4-bit.au")), data!("tones-4-bit.au.f32"), 0.0);
    check(decode_au(data!("tones-5-bit.au")), data!("tones-5-bit.au.f32"), 0.0);
}

#[test]
fn gsm() {
    check(decode_gsm(data!("random-mono.gsm")), data!("random-mono.gsm.f32"), 0.0);
    check(decode_wav(data!("random-gsm.wav")), data!("random-gsm.wav.f32"), 0.0);
    check(decode_wav(data!("tones-msn-gsm.wav")), data!("tones-msn-gsm.wav.f32"), 0.0);
}

#[test]
fn dv() {
    check(decode_dv(data!("random-pal.dv")), data!("random-pal.dv.f32"), 0.0);
    check(decode_dv(data!("random-ntsc-12-bit.dv")), data!("random-ntsc-12-bit.dv.f32"), 0.0);
}

#[test]
fn ldac() {
    // There is no other decoder, so this is the sound that the encoder got. The last two have a lower bitrate.
    check(decode_ldac(data!("tones-stereo.ldac")), data!("tones-stereo.ldac.f32"), 3e-3);
    check(decode_ldac(data!("tones-dual.ldac")), data!("tones-dual.ldac.f32"), 0.1);
    check(decode_ldac(data!("tones-mono.ldac")), data!("tones-mono.ldac.f32"), 0.1);
}

#[test]
fn sbc() {
    // FFmpeg calculates with 16 bits, so it is a few steps away.
    check(decode_sbc(data!("random-stereo.sbc")), data!("random-stereo.sbc.f32"), 1e-3);
    check(decode_sbc(data!("random-dual.sbc")), data!("random-dual.sbc.f32"), 1e-3);
    check(decode_sbc(data!("tones-calls.sbc")), data!("tones-calls.sbc.f32"), 1e-3);
}

#[test]
fn bink() {
    check(decode_bink(data!("random-stereo-dct.bik")), data!("random-stereo-dct.bik.f32"), 1e-5);
    check(decode_bink(data!("random-stereo-rdft.bik")), data!("random-stereo-rdft.bik.f32"), 1e-5);
    check(decode_bink(data!("random-mono-old.bik")), data!("random-mono-old.bik.f32"), 1e-5);
}

#[test]
fn smacker() {
    check(decode_smacker(data!("random-stereo.smk")), data!("random-stereo.smk.f32"), 0.0);
    check(decode_smacker(data!("random-mono.smk")), data!("random-mono.smk.f32"), 0.0);
}

#[test]
fn amr() {
    check(decode_amr(data!("tones.amr")), data!("tones.amr.f32"), 0.0);
    check(decode_amr(data!("tones.awb")), data!("tones.awb.f32"), 0.0);
}

#[test]
fn speex() {
    check(decode_speex(data!("random-narrow.spx")), data!("random-narrow.spx.f32"), 1e-5);
    check(decode_speex(data!("random-wide.spx")), data!("random-wide.spx.f32"), 1e-5);
    check(decode_speex(data!("random-ultra-wide.spx")), data!("random-ultra-wide.spx.f32"), 1e-5);
    check(decode_speex(data!("tones.spx")), data!("tones.spx.f32"), 1e-5);
}

#[test]
fn speex_makes_up_missing_packets() {
    let mut decoder = speex::Decoder::new(speex::Band::Wide);
    // A frame in the mode for voices, without a band above.
    let frame = decoder.decode(&[0x0f, 0x5a, 0x31, 0x86, 0xf4, 0x00]).unwrap();
    assert_eq!(frame.len(), 320);
    let missing = decoder.conceal();
    assert_eq!(missing.len(), 320);
    assert!(missing.channels()[0].iter().any(|sample| sample.abs() > 1e-4));
}

/// A WAV file with one channel, 8000 Hz and packets of this size.
fn telephone_wav(code: u16, block: u16, data: &[u8]) -> Vec<u8> {
    let mut file = b"RIFF\0\0\0\0WAVEfmt \x12\0\0\0".to_vec();
    file.extend(code.to_le_bytes());
    file.extend([1, 0, 0x40, 0x1f, 0, 0, 0, 0, 0, 0]);
    file.extend(block.to_le_bytes());
    file.extend([0; 4]);
    file.extend(b"data");
    file.extend((data.len() as u32).to_le_bytes());
    file.extend(data);
    file
}

fn interleaved(frames: Results) -> Vec<f32> {
    frames.into_iter().flat_map(|frame| frame.unwrap().to_interleaved()).collect()
}

#[test]
fn cook() {
    // The files have no noise, as it is random. FFmpeg leaves out one packet more at the start
    for (file, expected) in [
        (data!("random-mono.rm").as_slice(), data!("random-mono.rm.f32").as_slice()),
        (data!("random-stereo.rm"), data!("random-stereo.rm.f32")),
        (data!("random-surround.rm"), data!("random-surround.rm.f32")),
    ] {
        check(decode_real(file)[1..].to_vec(), expected, 2e-5);
    }
    use Speaker::*;
    let file = real::RealFile::new(data!("random-surround.rm")).unwrap();
    assert_eq!(file.speakers(), [FrontLeft, FrontRight, FrontCenter, BackLeft, BackRight]);
    assert_eq!((file.codec(), file.sample_rate()), (b"cook", 44100));
    assert_eq!(file.packets().count(), 8);
    assert_eq!(real::tracks(data!("random-surround.rm")), Ok(1));
    assert!(real::RealFile::with_track(data!("random-surround.rm"), 1).is_err());

    // Without the end, only some packets of a group are there
    let file = data!("random-mono.rm");
    let frames = decode_real(&file[..file.len() - 300]);
    assert_eq!(frames.iter().filter(|frame| frame.is_err()).count(), 3);
    assert!(cook::Decoder::new(44100, 2, 100, &[1, 0, 0, 1, 4, 0, 0, 90]).is_err());
}

#[test]
fn ac3_in_real_audio() {
    let sound = data!("tones.ac3");
    let packets: Vec<&[u8]> = ac3::Ac3Reader::new(sound).map(|packet| packet.unwrap()).collect();
    let size = packets[0].len() as u16;
    let mut head = b".ra\xfd\0\x04\0\0.ra4\0\0\0\0\0\x04\0\0\0\0\0\0".to_vec();
    head.extend([0; 16]);
    head.extend([0, 1]);
    head.extend(size.to_be_bytes());
    head.extend([0; 4]);
    head.extend([0xac, 0x44, 0, 0, 0, 16, 0, 2]);
    head.extend(b"\x04Int0\x04dnet\0\0\0");
    let rest = (head.len() as u32 - 16).to_be_bytes();
    head[18..22].copy_from_slice(&rest);
    for packet in packets {
        assert_eq!(packet.len(), size.into());
        head.extend(packet.chunks(2).flat_map(|pair| [pair[1], pair[0]]));
    }
    assert!(interleaved(decode_real(&head)) == interleaved(decode_ac3(sound)));
}

#[test]
fn g728() {
    let file = data!("random.g728");
    check(decode_g728(file), data!("random.g728.f32"), 1e-5);
    let wav = telephone_wav(0x41, 5, file);
    assert!(interleaved(decode_wav(&wav)) == interleaved(decode_g728(file)));

    let mut decoder = g728::Decoder::new();
    assert!(decoder.decode(&[0; 4]).is_err());
    decoder.decode(file).unwrap();
    // A lost packet goes on, and a long break gets silent
    let loudest = |frame: Frame| frame.channels()[0].iter().fold(0.0f32, |a, b| a.max(b.abs()));
    assert!(loudest(decoder.conceal(5)) > 0.0);
    (0..100).for_each(|_| drop(decoder.conceal(5)));
    assert!(loudest(decoder.conceal(5)) < 0.01);
}

#[test]
fn g7231() {
    let file = data!("random.g7231");
    check(decode_g7231(file), data!("random.g7231.f32"), 0.005);
    check(decode_g7231(data!("random-pauses.g7231")), data!("random-pauses.g7231.f32"), 0.015);

    // All packets have the same size in WAV files. The first 10 have 24 bytes, and then 20
    let whole = interleaved(decode_g7231(file));
    let wav = telephone_wav(0x42, 24, &file[..240]);
    assert!(interleaved(decode_wav(&wav)) == whole[..2400]);
    let small = &file[240..440];
    let wav = telephone_wav(0x42, 20, small);
    assert!(interleaved(decode_wav(&wav)) == interleaved(decode_g7231(small)));

    let mut decoder = g7231::Decoder::new();
    assert!(decoder.decode(&[0; 23]).is_err());
    assert!(decoder.decode(&[0xff; 24]).is_ok());
    let frame = g7231::Decoder::new().decode(file).unwrap();
    assert_eq!(frame.to_interleaved(), whole);
    decoder.decode(file).unwrap();
    // It gets silent when more than three packets are lost
    assert!(decoder.conceal().channels()[0].iter().any(|&sample| sample != 0.0));
    (0..10).for_each(|_| drop(decoder.conceal()));
    assert!(decoder.conceal().channels()[0].iter().all(|sample| sample.abs() < 0.001));
}

#[test]
fn g729() {
    check(decode_g729(data!("random.g729")), data!("random.g729.f32"), 0.0);
    check(decode_g729_pauses(data!("random-pauses.g729p")), data!("random-pauses.g729p.f32"), 0.0);
    // Nothing else than these sizes is possible
    assert!(g729::Decoder::new().decode(&[0; 5]).is_err());
    assert_eq!(g729::Decoder::new().decode(&[0; 22]).unwrap().len(), 240);
}

#[test]
fn ilbc() {
    check(decode_ilbc(data!("random-20.lbc")), data!("random-20.lbc.f32"), 1e-5);
    check(decode_ilbc(data!("random-30.lbc")), data!("random-30.lbc.f32"), 1e-5);
}

#[test]
fn atrac9() {
    check(decode_wav(data!("random-stereo.at9")), data!("random-stereo.at9.f32"), 1e-5);
    check(decode_wav(data!("random-mono.at9")), data!("random-mono.at9.f32"), 1e-5);
    check(decode_wav(data!("random-5.1.at9")), data!("random-5.1.at9.f32"), 1e-5);
    check(decode_wav(data!("random-96-khz.at9")), data!("random-96-khz.at9.f32"), 1e-5);
    // After a damaged packet, the next one starts anew
    let mut decoder = audio_tracer::atrac9::Decoder::new([0xfe, 0x74, 0x17, 0xf0]).unwrap();
    assert_eq!((decoder.block(), decoder.samples()), (768, 1024));
    assert!(decoder.decode(&[0xff; 768]).is_err());
    assert!(decoder.decode(&[0; 767]).is_err());
}

#[test]
fn lc3() {
    // liblc3 calculates some powers less exactly
    check(decode_lc3(data!("tones-2.5ms.lc3")), data!("tones-2.5ms.lc3.f32"), 1e-4);
    check(decode_lc3(data!("tones-5ms.lc3")), data!("tones-5ms.lc3.f32"), 1e-4);
    check(decode_lc3(data!("tones-7.5ms.lc3")), data!("tones-7.5ms.lc3.f32"), 1e-4);
    check(decode_lc3(data!("tones-10ms.lc3")), data!("tones-10ms.lc3.f32"), 1e-4);
    check(decode_lc3(data!("tones-wide.lc3")), data!("tones-wide.lc3.f32"), 1e-4);
    check(decode_lc3(data!("tones-high.lc3")), data!("tones-high.lc3.f32"), 1e-4);
    // Packets with 7.5 milliseconds can not have a high resolution
    assert!(lc3::Decoder::new(lc3::Length::Ms7_5, 48000, true, 1).is_err());
}

#[test]
fn shorten() {
    check(decode_shorten(data!("random-stereo.shn")), data!("random-stereo.shn.f32"), 0.0);
    check(decode_shorten(data!("random-mono.shn")), data!("random-mono.shn.f32"), 0.0);
}

#[test]
fn adx() {
    check(decode_adx(data!("random-stereo.adx")), data!("random-stereo.adx.f32"), 0.0);
}

#[test]
fn hca() {
    // The sound was made with the crate `cridecoder`, as FFmpeg does not know version 3.
    check(decode_hca(data!("random-stereo.hca")), data!("random-stereo.hca.f32"), 1e-5);
    check(decode_hca(data!("random-5.1.hca")), data!("random-5.1.hca.f32"), 1e-5);
    let encrypted = data!("tones-encrypted.hca");
    check(decode_encrypted_hca(encrypted), data!("tones-encrypted.hca.f32"), 1e-5);
    assert!(matches!(hca::HcaFile::new(encrypted), Err(DecodeError::Unsupported(_))));
}

#[test]
fn mp1() {
    check(decode_mp1(data!("random-stereo.mp1")), data!("random-stereo.mp1.f32"), 1e-5);
    check(decode_mp1(data!("random-mono.mp1")), data!("random-mono.mp1.f32"), 1e-5);
    // The two layers do not read the frames of each other.
    assert!(decode_mp1(data!("random-mono.mp2")).iter().all(Result::is_err));
    assert!(decode_mp2(data!("random-mono.mp1")).iter().all(Result::is_err));
}

#[test]
fn mp2() {
    check(decode_mp2(data!("random-stereo.mp2")), data!("random-stereo.mp2.f32"), 1e-5);
    check(decode_mp2(data!("random-mono.mp2")), data!("random-mono.mp2.f32"), 1e-5);
}

#[test]
fn mp1_and_mp2_without_a_bitrate() {
    // The reference is the same file with its bitrate
    let (file, expected) = (data!("noise-free-format.mp2"), data!("noise-free-format.mp2.f32"));
    check(decode_mp2(file), expected, 1e-5);
    // After damage, it goes on with the next frame
    let packets: Vec<&[u8]> = mp2::Mp2Reader::new(file).map(|packet| packet.unwrap()).collect();
    let mut damaged = file.to_vec();
    damaged[packets[0].len()] = 0;
    let frames = decode_mp2(&damaged);
    assert_eq!(frames.iter().filter(|frame| frame.is_err()).count(), 1);
    assert_eq!(frames.len(), packets.len());

    let file = data!("random-mono.mp1");
    let packets: Vec<&[u8]> = mp1::Mp1Reader::new(file).map(|packet| packet.unwrap()).collect();
    let size = packets.iter().map(|packet| packet.len()).max().unwrap();
    let mut free = Vec::new();
    for packet in packets {
        let start = free.len();
        free.extend(packet);
        free[start + 2] &= 0x0d;
        free.resize(start + size, 0);
    }
    assert!(interleaved(decode_mp1(&free)) == interleaved(decode_mp1(file)));
}

#[test]
fn mp3() {
    check(decode_mp3(data!("random-stereo.mp3")), data!("random-stereo.mp3.f32"), 1e-5);
    check(decode_mp3(data!("random-mono.mp3")), data!("random-mono.mp3.f32"), 1e-5);
}

#[test]
fn truehd() {
    check(decode_truehd(data!("random-7.1.thd")), data!("random-7.1.thd.f32"), 0.0);
    check(decode_truehd(data!("random-5.1.mlp")), data!("random-5.1.mlp.f32"), 0.0);
}

/// How loud the first part is without what is in the second one, in decibels below it. The second one
/// is made as loud as it is in the first one, and that factor is returned too.
fn compare(samples: &[f32], expected: &[f32]) -> (f64, f64) {
    let product = |a: &[f32], b: &[f32]| -> f64 {
        a.iter().zip(b).map(|(&a, &b)| f64::from(a) * f64::from(b)).sum()
    };
    let factor = product(samples, expected) / product(expected, expected);
    let rest: Vec<f32> = samples.iter().zip(expected).map(|(a, b)| a - b * factor as f32).collect();
    (factor, 10.0 * (product(samples, samples) / product(&rest, &rest)).log10())
}

#[test]
fn objects_of_eac3() {
    // Both files have one object at the back right, above the listener. The encoder of Dolby made them
    // from noise. The other file is a part of that noise.
    let noise: Vec<f32> = data!("objects.eac3.f32")
        .chunks_exact(4)
        .map(|bytes| f32::from_le_bytes(bytes.try_into().unwrap()))
        .collect();
    for (file, limit) in
        [(&data!("objects-5.1.eac3")[..], 23.0), (&data!("objects-7.1.eac3")[..], 40.0)]
    {
        let frames: Vec<Frame> = ac3_objects(file).into_iter().map(Result::unwrap).collect();
        let loudness = |i: usize| -> f32 {
            frames.iter().flat_map(|frame| frame.objects()[i].samples()).map(|a| a * a).sum()
        };
        assert!(frames.iter().all(|frame| frame.speakers() == [Speaker::LowFrequency]));
        assert!(frames.iter().all(|frame| frame.objects().len() == 15 && frame.len() == 1536));
        let loudest = (0..15).max_by(|&a, &b| loudness(a).total_cmp(&loudness(b))).unwrap();
        let place = frames[0].objects()[loudest].moves()[0].place;
        assert_eq!(place.position, [1.0, -1.0, 1.0]);
        assert_eq!((place.gain, place.size), (1.0, [0.0; 3]));
        let samples: Vec<f32> =
            frames.iter().flat_map(|frame| frame.objects()[loudest].samples()).copied().collect();
        let (factor, distance) = compare(&samples[3000..7000], &noise);
        assert!((factor - 1.0).abs() < 0.03, "{factor}");
        assert!(distance > limit, "{distance}");
        // Without objects, it is in the channels.
        let frames = decode_ac3(file);
        assert!(frames.iter().flatten().all(|frame| frame.objects().is_empty()));
        assert!(frames.iter().flatten().all(|frame| frame.speakers().len() >= 6));
    }
}

#[test]
fn objects_of_truehd() {
    let frames: Vec<Frame> =
        truehd_objects(data!("objects.thd")).into_iter().map(Result::unwrap).collect();
    // The first places come some packets after the start. Until then, it has the normal channels.
    let start = frames.iter().position(|frame| !frame.objects().is_empty()).unwrap();
    assert!(frames[..start].iter().all(|frame| frame.speakers().len() == 8));
    assert!(frames[start..].iter().all(|frame| frame.speakers() == [Speaker::LowFrequency]));
    assert!(frames[start..].iter().all(|frame| frame.objects().len() == 15));
    assert!(frames[start].objects().iter().all(|object| object.moves()[0].start == 0));
    // The file has a check for the samples of each part, and they were right for all of them.
    let samples = frames[start..].iter().flat_map(|frame| {
        let objects = frame.objects().iter().map(|object| object.samples());
        frame.channels().iter().map(|samples| &samples[..]).chain(objects)
    });
    let bytes: Vec<u8> = samples
        .flatten()
        .flat_map(|sample| ((sample * 8_388_608.0) as i32).to_le_bytes())
        .collect();
    assert_eq!((start, crc32(&bytes)), (29, 3_071_215_470));
}

#[test]
fn objects_are_as_loud_as_in_the_mix_of_dolby() {
    use Speaker::*;
    // The normal channels are what the encoder made of the same object, for speakers that are not
    // above the listener.
    let file = data!("objects-5.1.eac3");
    let speakers = [FrontLeft, FrontRight, FrontCenter, LowFrequency, SideLeft, SideRight];
    let loudness = |frames: Results, start: usize| -> Vec<f32> {
        let sum = |i: usize| -> f32 {
            let frames = frames[start..][..4].iter().map(|frame| frame.as_ref().unwrap());
            frames.flat_map(|frame| &frame.channels()[i]).map(|a| a * a).sum()
        };
        (0..speakers.len()).map(sum).collect()
    };
    // Objects come about one frame later.
    let rendered = loudness(render(ac3_objects(file), &speakers), 2);
    let expected = loudness(decode_ac3(file), 1);
    assert!(expected[5] > 1.0);
    for (a, b) in rendered.iter().zip(&expected) {
        assert!((a - b).abs() < 0.06 * expected[5], "{rendered:?} {expected:?}");
    }
}

#[test]
fn tta() {
    check(decode_tta(data!("random-stereo.tta")), data!("random-stereo.tta.f32"), 0.0);
    check(decode_tta(data!("random-7.1.tta")), data!("random-7.1.tta.f32"), 0.0);
}

#[test]
fn wavpack() {
    check(decode_wavpack(data!("random-stereo.wv")), data!("random-stereo.wv.f32"), 0.0);
    check(decode_wavpack(data!("random-5.1.wv")), data!("random-5.1.wv.f32"), 0.0);
    check(decode_wavpack(data!("random-float.wv")), data!("random-float.wv.f32"), 0.0);
    check(decode_wavpack(data!("random-32-bit.wv")), data!("random-32-bit.wv.f32"), 0.0);
    check(decode_wavpack(data!("random-lossy.wv")), data!("random-lossy.wv.f32"), 0.0);
    let frames = decode_corrected(data!("random-lossy.wv"), data!("random-lossy.wvc"));
    check(frames, data!("random-lossy.wvc.f32"), 0.0);
}

#[test]
fn old_wavpack() {
    check(decode_old_wavpack(data!("random-2.wv")), data!("random-2.wv.f32"), 0.0);
    check(decode_old_wavpack(data!("random-3-24-bit.wv")), data!("random-3-24-bit.wv.f32"), 0.0);
    check(decode_old_wavpack(data!("random-3-extreme.wv")), data!("random-3-extreme.wv.f32"), 0.0);
    check(decode_old_hybrid(data!("random-3-hybrid.wvc")), data!("random-3-hybrid.wv.f32"), 0.0);
}

#[test]
fn wavpack_with_dsd() {
    let frame = decode_wavpack(data!("tones-dsd.wv")).remove(0).unwrap();
    assert_eq!((frame.sample_rate(), frame.len()), (352800, 8192));
    for (samples, tone) in frame.channels().iter().zip([1000.0, 3000.0]) {
        // Ten times 1 ms, without the start
        let samples = &samples[1000..4528];
        for other in [1000.0, 3000.0] {
            let expected = if other == tone { 0.4 } else { 0.0 };
            let loudness = strength(samples, other, 352800.0);
            assert!((loudness - expected).abs() < 0.01, "{loudness} of {other} Hz");
        }
    }
}

#[test]
fn ape() {
    check(decode_ape(data!("version-3.80-normal.ape")), data!("version-3.80-normal.ape.f32"), 0.0);
    check(decode_ape(data!("version-3.81-high.ape")), data!("version-3.81-high.ape.f32"), 0.0);
    check(decode_ape(data!("version-3.85-high.ape")), data!("version-3.85-high.ape.f32"), 0.0);
    check(
        decode_ape(data!("version-3.91-extra-high.ape")),
        data!("version-3.91-extra-high.ape.f32"),
        0.0,
    );
    check(decode_ape(data!("version-3.95-high.ape")), data!("version-3.95-high.ape.f32"), 0.0);
    check(decode_ape(data!("version-3.99-fast.ape")), data!("version-3.99-fast.ape.f32"), 0.0);
    check(decode_ape(data!("version-3.99-insane.ape")), data!("version-3.99-insane.ape.f32"), 0.0);
    check(decode_ape(data!("random-5.1.ape")), data!("random-5.1.ape.f32"), 0.0);
    check(decode_ape(data!("random-32-bit.ape")), data!("random-32-bit.ape.f32"), 0.0);
}

#[test]
fn dts_in_a_dtshd_file() {
    let stream: &[u8] = data!("random-lossless.dts");
    let mut file = Vec::new();
    for (name, chunk) in [(b"DTSHDHDR", &[0; 28][..]), (b"STRMDATA", stream), (b"BUILDVER", b"1")] {
        file.extend(name);
        file.extend((chunk.len() as u64).to_be_bytes());
        file.extend(chunk);
    }
    let packets = dts::DtsReader::new(&file).map(Result::unwrap);
    assert!(packets.eq(dts::DtsReader::new(stream).map(Result::unwrap)));
}

#[test]
fn damaged_lossless_dts_is_played_as_normal_dts() {
    let mut file = data!("back-center-lossless.dts").to_vec();
    // The normal frames have 1024 bytes.
    let packets = dts::DtsReader::new(&file).map(Result::unwrap);
    let expected =
        decode_dts(&packets.flat_map(|packet| &packet[..1024]).copied().collect::<Vec<_>>());
    let starts = file.windows(4).enumerate().filter(|(_, four)| four == b"\x41\xa2\x95\x47");
    let starts: Vec<usize> = starts.map(|(i, _)| i).collect();
    assert_eq!(starts.len(), 3);
    starts.into_iter().for_each(|start| file[start] = 0);
    // Whole numbers round in another way, and sound that is too loud gets lost earlier. The low
    // frequencies have another filter.
    for (a, b) in decode_dts(&file).iter().zip(&expected) {
        let (a, b) = (a.as_ref().unwrap(), b.as_ref().unwrap());
        assert_eq!(a.speakers(), b.speakers());
        for ((a, b), speaker) in a.channels().iter().zip(b.channels()).zip(b.speakers()) {
            let count = a.iter().zip(b).filter(|(a, b)| (*a - *b).abs() < 1e-4).count();
            assert!(count > 300 || *speaker == Speaker::LowFrequency, "{speaker:?}: {count}");
        }
    }
}

#[test]
fn vorbis() {
    check(decode_ogg(data!("stereo.ogg")), data!("stereo.ogg.f32"), 1e-6);
}

#[test]
fn uncompressed_files() {
    check(decode_aiff(data!("random-stereo.aiff")), data!("random-stereo.aiff.f32"), 0.0);
    check(decode_aiff(data!("random-mono.aiff")), data!("random-mono.aiff.f32"), 0.0);
    check(decode_au(data!("random-stereo.au")), data!("random-stereo.au.f32"), 0.0);
    check(decode_caf(data!("random-5.1.caf")), data!("random-5.1.caf.f32"), 0.0);
    check(decode_wav(data!("random-stereo.w64")), data!("random-stereo.w64.f32"), 0.0);
}

#[test]
fn caf_with_alac() {
    // The last packet has more samples than the file.
    check(decode_caf(data!("random-stereo.caf")), data!("random-stereo.caf.f32"), 0.0);
    let file = caf::CafFile::new(data!("random-stereo.caf")).unwrap();
    assert_eq!(file.codec(), b"alac");
    let mut decoder = alac::Decoder::new(file.settings()).unwrap();
    let packets: Vec<_> = file.packets().map(Result::unwrap).collect();
    assert_eq!(packets.len(), 1);
    assert_eq!(decoder.decode(packets[0]).unwrap().sample_rate(), file.sample_rate());
}

/// The bits of a file, with one byte for each channel after the other.
fn bits(file: &[u8]) -> Vec<u8> {
    let mut bits = Vec::new();
    for packet in dsd::DsdFile::new(file).unwrap().packets() {
        let packet = packet.unwrap();
        for i in 0..packet[0].len() {
            bits.extend(packet.iter().map(|channel| channel[i]));
        }
    }
    bits
}

#[test]
fn dsd() {
    assert_eq!(bits(data!("random.dsf")), data!("random.dsf.bits"));
    assert_eq!(bits(data!("random-dst.dff")), data!("random-dst.dff.bits"));
    let frames = decode_dsd(data!("random-dst.dff"));
    assert_eq!(frames.len(), 2);
    let frame = frames[0].as_ref().unwrap();
    assert_eq!((frame.sample_rate(), frame.len()), (352800, 4704));
    assert_eq!(frame.speakers(), [Speaker::FrontLeft, Speaker::FrontRight]);
}

/// A part of a DFF file. Such files only have parts with an even size.
fn dff_part(name: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut part = name.to_vec();
    part.extend((data.len() as u64).to_be_bytes());
    part.extend(data);
    part
}

#[test]
fn dst_gives_the_same_as_its_bits() {
    let compressed = data!("random-dst.dff");
    // The compressed part has 12 bytes for its head, and starts with its rate.
    let rate = compressed.windows(4).position(|name| name == b"FRTE").unwrap();
    let mut file = compressed[..rate - 12].to_vec();
    file.extend(dff_part(b"DSD ", data!("random-dst.dff.bits")));
    let join = |frames: Results| -> Vec<f32> {
        frames.iter().flat_map(|frame| frame.as_ref().unwrap().to_interleaved()).collect()
    };
    assert_eq!(join(decode_dsd(&file)), join(decode_dsd(compressed)));
}

#[test]
fn wav() {
    let mut file = b"RIFF\x2c\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0".to_vec();
    file.extend(44100u32.to_le_bytes());
    file.extend(176400u32.to_le_bytes());
    file.extend(b"\x04\0\x10\0data\x08\0\0\0");
    let samples = [0i16, 16384, -32768, 32767];
    file.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
    let frame = decode_wav(&file).remove(0).unwrap();
    assert_eq!(frame.sample_rate(), 44100);
    assert_eq!(frame.speakers(), [Speaker::FrontLeft, Speaker::FrontRight]);
    assert_eq!(frame.channels(), [[0.0, -1.0], [0.5, 32767.0 / 32768.0]]);
    assert_eq!(frame.to_i16(), samples);
}

#[test]
fn uncompressed_frames_are_the_same_as_in_the_decoder() {
    let file = wav::WavFile::new(data!("random-stereo.w64")).unwrap();
    let frames: Vec<_> = file.frames().map(Result::unwrap).collect();
    assert!(frames[..frames.len() - 1].iter().all(|frame| frame.len() == 4096));
    let samples: Vec<f32> = frames.iter().flat_map(Frame::to_interleaved).collect();
    let frame = file.decoder().unwrap().decode(file.data()).unwrap();
    assert_eq!(samples, frame.to_interleaved());
}

#[test]
fn adpcm() {
    check(decode_wav(data!("random-stereo-ms.wav")), data!("random-stereo-ms.wav.f32"), 0.0);
    // This comparison is with libsndfile, as FFmpeg rounds in another way.
    check(decode_wav(data!("random-stereo-ima.wav")), data!("random-stereo-ima.wav.f32"), 0.0);
    check(decode_wav(data!("random-3-bit-ima.wav")), data!("random-3-bit-ima.wav.f32"), 0.005);
    check(decode_aiff(data!("random-stereo-ima.aiff")), data!("random-stereo-ima.aiff.f32"), 0.0);
    check(decode_caf(data!("random-stereo-ima.caf")), data!("random-stereo-ima.caf.f32"), 0.0);
}

/// A WAV file with ADPCM. The numbers are the code of the format and the size of a packet.
fn adpcm_wav(code: u16, channels: u16, block: u16, parts: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut file = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0".to_vec();
    file.extend([code, channels].iter().flat_map(|number| number.to_le_bytes()));
    file.extend([22050u32, 11025].iter().flat_map(|number| number.to_le_bytes()));
    file.extend([block, 4].iter().flat_map(|number| number.to_le_bytes()));
    for (name, data) in parts {
        file.extend(*name);
        file.extend((data.len() as u32).to_le_bytes());
        file.extend(*data);
    }
    file
}

fn total(frames: &Results) -> usize {
    frames.iter().map(|frame| frame.as_ref().unwrap().len()).sum()
}

#[test]
fn adpcm_length() {
    // Two packets with 17 samples, and one with 9
    let data = [0; 32];
    let sound = (b"data", &data[..]);
    for (length, expected) in [(43, 43), (30, 30), (26, 43), (44, 43), (0, 43)] {
        let length = u32::to_le_bytes(length);
        let length = (b"fact", &length[..]);
        for parts in [[length, sound], [sound, length]] {
            let file = adpcm_wav(0x11, 1, 12, &parts);
            assert_eq!(wav::WavFile::new(&file).unwrap().len(), expected as u64);
            assert_eq!(total(&decode_wav(&file)), expected);
        }
    }
    // What is left at the end is too small for a sample.
    let file = adpcm_wav(0x11, 1, 12, &[(b"data", &data[..26])]);
    assert_eq!(total(&decode_wav(&file)), 34);
    // The packets for the Xbox have 65 samples, but the last one does not count.
    let file = adpcm_wav(0x69, 2, 72, &[(b"data", &[0; 144])]);
    assert_eq!(total(&decode_wav(&file)), 128);
}

#[test]
fn adpcm_with_many_channels() {
    let mut random = Random(5);
    let mut mono = vec![Vec::new(); 6];
    let mut packet = Vec::new();
    for part in 0..9 {
        for channel in &mut mono {
            let mut bytes: Vec<u8> = (0..4).map(|_| random.below(256) as u8).collect();
            if part == 0 {
                bytes[2] = random.below(89) as u8;
            }
            packet.extend(&bytes);
            channel.extend(bytes);
        }
    }
    let format = |block| adpcm::Format::ima(block, 4);
    let speakers = [Speaker::Unknown; 6];
    let mut decoder = adpcm::Decoder::new(format(216), 48000, &speakers).unwrap();
    let frame = decoder.decode(&packet).unwrap();
    for (channel, packet) in frame.channels().iter().zip(&mono) {
        let mut decoder = adpcm::Decoder::new(format(36), 48000, &speakers[..1]).unwrap();
        assert_eq!(decoder.decode(packet).unwrap().channels()[0], *channel);
    }
}

#[test]
fn adpcm_goes_on_after_a_damaged_packet() {
    let mut data = [0; 36];
    data[14] = 89;
    let frames = decode_wav(&adpcm_wav(0x11, 1, 12, &[(b"data", &data)]));
    assert_eq!(frames.iter().map(Result::is_ok).collect::<Vec<_>>(), [true, false, true]);
}

#[test]
fn adpcm_that_does_not_exist() {
    use adpcm::{Decoder, Format};
    let stereo = [Speaker::FrontLeft, Speaker::FrontRight];
    let microsoft = |block| Format::microsoft(block, Vec::new());
    for (format, speakers) in [
        (microsoft(13), &stereo[..]),
        (microsoft(256), &[Speaker::Unknown; 3]),
        (Format::ima(7, 4), &stereo),
        (Format::ima(256, 5), &stereo),
        (Format::Apple, &[]),
    ] {
        assert!(Decoder::new(format, 48000, speakers).is_err());
    }
    let file = wav::WavFile::new(data!("random-stereo-ms.wav")).unwrap();
    assert!(file.decoder().is_none());
    assert!(file.format().is_none());
    assert_eq!(file.adpcm_decoder().unwrap().samples(), 244);
}

/// How loud a tone is.
fn strength(samples: &[f32], frequency: f32, sample_rate: f32) -> f32 {
    let step = 2.0 * std::f32::consts::PI * frequency / sample_rate;
    let part = |f: fn(f32) -> f32| -> f32 {
        samples.iter().enumerate().map(|(i, s)| s * f(step * i as f32)).sum()
    };
    part(f32::cos).hypot(part(f32::sin)) * 2.0 / samples.len() as f32
}

#[test]
fn musepack() {
    check(decode_musepack(data!("random-5.mpc")), data!("random-5.mpc.f32"), 1e-5);
    check(decode_musepack(data!("random-6.mpc")), data!("random-6.mpc.f32"), 1e-5);
    check(decode_musepack(data!("random-7.mpc")), data!("random-7.mpc.f32"), 1e-4);
    check(decode_musepack(data!("random-8.mpc")), data!("random-8.mpc.f32"), 1e-4);
}

#[test]
fn wma() {
    check(decode_wma(data!("tones-1.wma")), data!("tones-1.wma.f32"), 1e-5);
    check(decode_wma(data!("tones-2.wma")), data!("tones-2.wma.f32"), 1e-5);
    let expected = data!("random-filter.wma.f32");
    check(decode_wma(data!("random-filter.wma")), expected, 1e-5);
    let expected = data!("random-stereo-pro.wma.f32");
    check(decode_wma(data!("random-stereo-pro.wma")), expected, 1e-5);
    check(decode_wma(data!("random-5.1-pro.wma")), data!("random-5.1-pro.wma.f32"), 1e-5);
    let expected = data!("random-stereo-lossless.wma.f32");
    check(decode_wma(data!("random-stereo-lossless.wma")), expected, 0.0);
    let expected = data!("random-3.0-lossless.wma.f32");
    check(decode_wma(data!("random-3.0-lossless.wma")), expected, 0.0);
}

/// The settings of WMA. The format has some numbers of its own at the end.
fn wma_settings(code: u16, channels: u16, block: u16, own: &[u8]) -> Vec<u8> {
    let mut settings = Vec::new();
    settings.extend(code.to_le_bytes());
    settings.extend(channels.to_le_bytes());
    settings.extend(22050u32.to_le_bytes());
    settings.extend(4000u32.to_le_bytes());
    settings.extend(block.to_le_bytes());
    settings.extend(16u16.to_le_bytes());
    settings.extend((own.len() as u16).to_le_bytes());
    settings.extend(own);
    settings
}

#[test]
fn xma() {
    let expected = data!("random-stereo.xma.f32");
    check(decode_xma(data!("random-stereo.xma")), expected, 1e-5);
    // FFmpeg leaves out the end if there is more than one stream.
    let mut frames = decode_xma(data!("random-3.0.xma"));
    assert_eq!(frames.iter().flatten().map(Frame::len).sum::<usize>(), 7523);
    frames.truncate(13);
    check(frames, data!("random-3.0.xma.f32"), 1e-5);
    // The same packets as in the WMA file
    check(decode_xma(data!("tones-2.xwma")), data!("tones-2.wma.f32"), 1e-5);
}

/// Files for games leave out the last settings.
#[test]
fn xwma_without_all_settings() {
    for (code, block) in [(0x161u16, 4096u16), (0x162, 4096)] {
        let settings = &wma_settings(code, 2, block, &[]);
        let mut file = b"RIFF\0\0\0\0XWMAfmt ".to_vec();
        file.extend((settings.len() as u32).to_le_bytes());
        file.extend(settings);
        file.extend(b"data\0\0\0\0");
        assert_eq!(
            wma::XmaFile::new(&file).unwrap().speakers(),
            [Speaker::FrontLeft, Speaker::FrontRight]
        );
    }
}

#[test]
fn wma_that_is_not_supported() {
    let error = |settings: &[u8]| wma::Decoder::new(settings).err().unwrap();
    // WMA Voice
    assert!(matches!(error(&wma_settings(0x00a, 1, 200, &[0; 46])), DecodeError::Unsupported(_)));
    // MP3
    assert!(matches!(error(&wma_settings(0x055, 2, 200, &[0; 12])), DecodeError::Unsupported(_)));
    // The own numbers are missing.
    assert!(matches!(error(&wma_settings(0x162, 2, 200, &[])), DecodeError::Invalid(_)));
}

/// The samples of each channel as numbers with 24 bits.
fn whole(frame: &Frame) -> Vec<Vec<i32>> {
    let channel = |samples: &Vec<f32>| samples.iter().map(|s| (s * 8388608.0) as i32).collect();
    frame.channels().iter().map(channel).collect()
}

#[test]
fn lpcm_of_a_dvd() {
    let decode = |packet: &[u8]| lpcm::DvdDecoder::new().decode(packet).unwrap();
    // Three channels with 24 bits: first the upper bits of two samples each, then the lower ones
    let mut packet = vec![0, 0x92, 0x80];
    packet.extend([0x11, 0x12, 0x21, 0x22, 0x31, 0x32, 0x41, 0x42, 0x51, 0x52, 0x61, 0x62]);
    packet.extend([0x13, 0x23, 0x33, 0x43, 0x53, 0x63]);
    let frame = decode(&packet);
    assert_eq!(frame.sample_rate(), 96000);
    let left_right_center = [[0x111213, 0x414243], [0x212223, 0x515253], [0x313233, 0x616263]];
    assert_eq!(whole(&frame), left_right_center);

    // The same with 20 bits. Two samples share a byte for the lower ones.
    packet[1] = 0x42;
    packet.truncate(15);
    packet.extend([0x12, 0x34, 0x56]);
    let left_right_center = [[0x111210, 0x414240], [0x212220, 0x515250], [0x313230, 0x616260]];
    assert_eq!(whole(&decode(&packet)), left_right_center);

    assert_eq!(whole(&decode(&[0, 0x40, 0x80, 0xff, 0xff, 0, 0, 0xf1])), [[-16, 0x10]]);
    assert!(lpcm::DvdDecoder::new().decode(&[0, 0xc1, 0x80, 0, 0, 0, 0]).is_err());
    assert!(lpcm::DvdDecoder::new().decode(&[0, 1]).is_err());
}

#[test]
fn lpcm_that_goes_on_in_the_next_packet() {
    let mut decoder = lpcm::DvdDecoder::new();
    let first = decoder.decode(&[0, 0x80, 0x80, 1, 2, 4]).unwrap();
    assert!(first.is_empty());
    let second = decoder.decode(&[0, 0x80, 0x80, 5, 3, 6, 9]).unwrap();
    assert_eq!(whole(&second), [[0x010203, 0x040506]]);
    // Without the packet before, the rest of it is not used.
    decoder.reset();
    let third = decoder.decode(&[0, 0x80, 0x80, 1, 2, 4, 5, 3, 6]).unwrap();
    assert_eq!(third, second);
    // A new format does not go on with the old samples either.
    decoder.decode(&[0, 0x80, 0x80, 7]).unwrap();
    let fourth = decoder.decode(&[0, 0, 0x80, 1, 2, 3, 4]).unwrap();
    assert_eq!(whole(&fourth), [[0x010200, 0x030400]]);
}

#[test]
fn dvd_audio() {
    // 24 bits for the three front channels, and 20 for the others
    check(decode_aob(data!("random-5.1.aob")), data!("random-5.1.aob.f32"), 0.0);

    // The same file format with MLP, which goes on in the next packets
    let stream = data!("random-5.1.mlp");
    let mut file = vec![0, 0, 1, 0xba, 0x44, 0, 4, 0, 4, 1, 1, 0x89, 0xc3, 0xf8];
    for part in stream.chunks(701) {
        file.extend([0, 0, 1, 0xbd]);
        file.extend((part.len() as u16 + 10).to_be_bytes());
        file.extend([0x81, 0, 0, 0xa1, 0, 0, 3, 0, 0, 0]);
        file.extend(part);
    }
    assert!(interleaved(decode_aob(&file)) == interleaved(decode_truehd(stream)));

    let decode = |head: &[u8]| lpcm::DvdAudioDecoder::new().decode(head).map(|frame| frame.len());
    assert_eq!(decode(&[0xa0, 0, 0, 7, 0, 0, 0x10, 0x0f, 0x1f, 0, 1, 0, 0, 0, 0]), Ok(0));
    assert_eq!(decode(&[0xa0, 0, 0, 7, 0, 0, 0x10, 0x0f, 0x1f, 0, 0, 1, 2, 3, 4]), Ok(2));
    let other_rates = [0xa0, 0, 0, 7, 0, 0, 0x10, 0x00, 0x10, 0, 12];
    assert!(matches!(decode(&other_rates), Err(DecodeError::Unsupported(_))));
    assert!(decode(&[0xa0, 0, 0, 7, 0, 0, 0x10, 0x0f, 0x1f, 0, 21]).is_err());
    assert!(decode(&[0xa0, 0, 0, 9, 0]).is_err());
}

#[test]
fn lpcm_of_a_blu_ray_disc() {
    use Speaker::*;
    // 7.1 channels with 16 bits. The byte after the size of the samples is not used.
    let packet = [0, 16, 0xb4, 0x40, 0, 1, 0, 2, 0, 3, 0, 4, 0, 5, 0, 6, 0, 7, 0, 8, 0x55];
    let frame = lpcm::decode_blu_ray(&packet).unwrap();
    assert_eq!(frame.sample_rate(), 96000);
    let speakers = [
        FrontLeft,
        FrontRight,
        FrontCenter,
        LowFrequency,
        BackLeft,
        BackRight,
        SideLeft,
        SideRight,
    ];
    assert_eq!(frame.speakers(), speakers);
    let numbers: Vec<_> = whole(&frame).iter().map(|channel| channel[0] >> 8).collect();
    assert_eq!(numbers, [1, 2, 3, 8, 5, 6, 4, 7]);

    // One channel has an empty one after it.
    let frame = lpcm::decode_blu_ray(&[0, 6, 0x15, 0xc0, 1, 2, 3, 0, 0, 0]).unwrap();
    assert_eq!((frame.sample_rate(), whole(&frame)), (192_000, vec![vec![0x010203]]));

    // An unknown list of speakers, rate and size of samples, and packets that are cut off
    for packet in [[0, 0, 0x21, 0x40], [0, 0, 0x32, 0x40], [0, 0, 0x31, 0], [0, 4, 0x31, 0x40]] {
        assert!(lpcm::decode_blu_ray(&packet).is_err());
    }
    assert!(lpcm::decode_blu_ray(&[0, 0, 0x31]).is_err());
}

#[test]
fn channels_go_to_their_speakers() {
    use Speaker::*;
    let speakers = [FrontLeft, FrontRight, FrontCenter, LowFrequency, SideLeft, SideRight];
    let back = [FrontLeft, FrontRight, FrontCenter, LowFrequency, BackLeft, BackRight];
    let tones = [300.0, 500.0, 700.0, 60.0, 1100.0, 1300.0];
    for (frames, speakers) in [
        (decode_ac3(data!("tones.ac3")), speakers),
        (decode_ac3(data!("tones.eac3")), speakers),
        (decode_dts(data!("tones.dts")), speakers),
        (decode_ogg(data!("tones.ogg")), back),
        (decode_alac(data!("tones.alac")), back),
        (decode_truehd(data!("tones.thd")), speakers),
        (decode_tta(data!("tones.tta")), back),
        (decode_wavpack(data!("tones.wv")), back),
    ] {
        let mut channels = vec![Vec::new(); 6];
        for frame in frames.into_iter().map(Result::unwrap) {
            assert_eq!(frame.speakers(), speakers);
            channels.iter_mut().zip(frame.channels()).for_each(|(to, from)| to.extend(from));
        }
        for ((samples, tone), speaker) in channels.iter().zip(tones).zip(speakers) {
            // Without the silence that some formats have at the start
            let samples = &samples[1600..6400];
            let loudness = tones.map(|frequency| strength(samples, frequency, 48000.0));
            for (other, loudness) in tones.iter().zip(loudness) {
                if *other == tone {
                    // The encoders for DTS and Vorbis change how loud the low tone is.
                    assert!((0.2..0.4).contains(&loudness), "{speaker:?} has {loudness}");
                } else {
                    assert!(loudness < 0.02, "{speaker:?} has {loudness} of {other} Hz");
                }
            }
        }
    }
}

#[test]
fn dts_can_be_packed_in_four_ways() {
    let file: &[u8] = data!("random-surround.dts");
    let expected = decode_dts(file);
    let swap = |file: &[u8]| file.chunks(2).flat_map(|pair| [pair[1], pair[0]]).collect::<Vec<_>>();
    let mut short = Vec::new();
    for packet in dts::DtsReader::new(file) {
        let bits: Vec<u8> = packet
            .unwrap()
            .iter()
            .flat_map(|byte| (0..8).rev().map(move |i| byte >> i & 1))
            .collect();
        for bits in bits.chunks(14) {
            let word =
                (0..14).fold(0, |word: u16, i| word << 1 | u16::from(*bits.get(i).unwrap_or(&0)));
            // The two bits on top are the sign.
            let word = if word & 0x2000 > 0 { word | 0xc000 } else { word };
            short.extend(word.to_be_bytes());
        }
    }
    for packed in [swap(file), swap(&short), short] {
        let frames = decode_dts(&packed);
        assert_eq!(frames.len(), expected.len());
        for (a, b) in frames.iter().zip(&expected) {
            assert_eq!(a.as_ref().unwrap().channels(), b.as_ref().unwrap().channels());
        }
    }
}

/// Whether the last frames are the same, apart from noise that is random.
fn has_same_end(a: &Results, b: &Results) -> bool {
    let end = |frames: &Results| frames.last().unwrap().as_ref().unwrap().to_interleaved();
    let (a, b) = (end(a), end(b));
    a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 0.005)
}

#[test]
fn dts_extensions_are_left_out() {
    let file: &[u8] = data!("tones.dts");
    let expected = decode_dts(file);
    let mut extended = Vec::new();
    for packet in dts::DtsReader::new(file) {
        extended.extend(packet.unwrap());
        extended.resize(extended.len().next_multiple_of(4), 0);
        // An extension with 200 bytes: 2 and 1 bits, then 8 bits, and 16 bits for the size
        let start = extended.len();
        extended.extend([0x64, 0x58, 0x20, 0x25, 0]);
        extended.extend((20u32 << 21 | 199 << 5).to_be_bytes());
        extended.resize(start + 200, 0x7f);
    }
    assert!(dts::DtsReader::new(&extended).all(|packet| packet.unwrap().len() > 200));
    let frames = decode_dts(&extended);
    assert_eq!(frames.len(), expected.len());
    for (a, b) in frames.iter().zip(&expected) {
        assert_eq!(a.as_ref().unwrap().channels(), b.as_ref().unwrap().channels());
    }
}

#[test]
fn readers_go_on_after_damage() {
    for (decode, file) in [FILES[2], FILES[7], FILES[11], FILES[25]] {
        let whole = decode(file);
        let middle = file.len() / 2;
        let mut damaged = file.to_vec();
        damaged[middle..middle + 40].fill(0x55);
        assert!(has_same_end(&decode(&damaged), &whole));

        // Bytes that do not belong there
        let mut damaged = file.to_vec();
        damaged.splice(middle..middle, [1, 2, 3, 4, 5]);
        let frames = decode(&damaged);
        assert!(frames.iter().any(Result::is_err));
        assert!(has_same_end(&frames, &whole));
    }
}

#[test]
fn vorbis_goes_on_after_a_lost_packet() {
    let packets: Vec<_> = ogg::OggReader::new(data!("stereo.ogg")).map(Result::unwrap).collect();
    let decode = |lost: usize| -> Results {
        let mut decoder = vorbis::Decoder::new(&packets[0].data, &packets[2].data).unwrap();
        let sound = packets.iter().enumerate().skip(3).filter(|(i, _)| *i != lost);
        sound.map(|(_, packet)| decoder.decode(&packet.data)).collect()
    };
    let whole = decode(0);
    let frames = decode(packets.len() / 2);
    assert_eq!(frames.len(), whole.len() - 1);
    assert!(has_same_end(&frames, &whole));
}

/// Numbers without a pattern.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % limit
    }
}

#[test]
fn files_name_the_speakers_in_the_order_of_their_frames() {
    let caf = caf::CafFile::new(data!("random-5.1.caf")).unwrap();
    assert_ne!(caf.speakers(), caf.stored_speakers());
    let wav = wav::WavFile::new(data!("random-stereo.w64")).unwrap();
    let ape = ape::ApeFile::new(data!("random-5.1.ape")).unwrap();
    let tta = tta::TtaFile::new(data!("random-7.1.tta")).unwrap();
    let mpc = musepack::MpcFile::new(data!("random-7.mpc")).unwrap();
    let mp3 = mp3::Mp3File::new(data!("random-stereo.mp3")).unwrap();
    let dsd = dsd::DsdFile::new(data!("random-dst.dff")).unwrap();
    let wma = wma::WmaFile::new(data!("random-5.1-pro.wma")).unwrap();
    let ogg = vorbis::OggFile::new(data!("stereo.ogg")).unwrap();
    let first = |frame: Option<Result<Frame, DecodeError>>| frame.unwrap().unwrap();
    for (speakers, sample_rate, frame) in [
        (caf.speakers(), caf.sample_rate(), first(caf.frames().next())),
        (wav.speakers(), wav.sample_rate(), first(wav.frames().next())),
        (ape.speakers(), ape.sample_rate(), first(ape.frames().next())),
        (tta.speakers(), tta.sample_rate(), first(tta.frames().next())),
        (mpc.speakers(), mpc.sample_rate(), first(mpc.frames().next())),
        (mp3.speakers(), mp3.sample_rate(), first(mp3.frames().next())),
        (dsd.speakers(), dsd.sample_rate(), first(dsd.frames().next())),
        (wma.speakers(), wma.sample_rate(), first(wma.frames().next())),
        (ogg.speakers(), ogg.sample_rate(), first(ogg.frames().next())),
    ] {
        assert_eq!((speakers, sample_rate), (frame.speakers(), frame.sample_rate()));
    }
}

#[test]
fn ogg_files_can_be_decoded_twice() {
    let file = vorbis::OggFile::new(data!("stereo.ogg")).unwrap();
    assert!(file.frames().eq(file.frames()));
}

#[test]
fn what_can_not_be_decoded_gives_one_error() {
    let mut file = data!("random-5.1.caf").to_vec();
    let codec = file.windows(4).position(|four| four == b"lpcm").unwrap();
    file[codec..][..4].copy_from_slice(b"aac ");
    let frames = decode_caf(&file);
    assert!(matches!(frames[..], [Err(DecodeError::Unsupported(_))]));

    // A file with a password
    let mut file = data!("random-stereo.tta").to_vec();
    file[4] = 2;
    repair_tta(&mut file);
    let frames = decode_tta(&file);
    assert!(matches!(frames[..], [Err(DecodeError::Unsupported(_))]));
}

#[test]
fn old_adpcm() {
    check(decode_wav(data!("random-yamaha.wav")), data!("random-yamaha.wav.f32"), 0.0);
    check(decode_wav(data!("random-creative.wav")), data!("random-creative.wav.f32"), 0.0);
    check(decode_wav(data!("random-dk4.wav")), data!("random-dk4.wav.f32"), 0.0);
    check(decode_wav(data!("random-dk3.wav")), data!("random-dk3.wav.f32"), 0.0);
    // FFmpeg rounds only the sum of the parts of a step
    check(decode_wav(data!("random-oki.wav")), data!("random-oki.wav.f32"), 6e-3);
    check(decode_aiff(data!("random-sdx2.aifc")), data!("random-sdx2.aifc.f32"), 0.0);
    check(decode_aiff(data!("random-cbd2.aifc")), data!("random-cbd2.aifc.f32"), 0.0);
    check(decode_vag(data!("random.vag")), data!("random.vag.f32"), 0.0);
    check(decode_brstm(data!("random-stereo.brstm")), data!("random-stereo.brstm.f32"), 0.0);
    check(decode_brstm(data!("random-stereo.bcstm")), data!("random-stereo.bcstm.f32"), 0.0);
    check(decode_brstm(data!("random-stereo.bfstm")), data!("random-stereo.bfstm.f32"), 0.0);
    check(decode_smaf(data!("random.mmf")), data!("random.mmf.f32"), 0.0);
    check(decode_flash(data!("random-flash.adpcm")), data!("random-flash.adpcm.f32"), 0.0);

    // The same sound without a file around it
    let file = data!("random-oki.wav");
    let sound = vox::VoxFile::new(&file[file.len() - 1024..], 22050).unwrap();
    assert!(interleaved(sound.frames().collect()) == interleaved(decode_wav(file)));
}

#[test]
fn gamecube_rounds_to_the_nearest_sample() {
    let format = adpcm::Format::gamecube(vec![[[1000, 0]; 8]]);
    let speakers = [Speaker::FrontCenter];
    let mut decoder = adpcm::Decoder::new(format, 32000, &speakers).unwrap();
    // The guess is 15.6 for the second sample, and 39.06 for the third
    let frame = decoder.decode(&[5, 0x12, 0x30, 0, 0, 0, 0, 0]).unwrap();
    assert_eq!(frame.to_i16()[..3], [32, 80, 135]);
}

#[test]
fn sound_of_old_computers() {
    // The references are from the description of the format and not from FFmpeg
    check(decode_svx(data!("random-fibonacci.8svx")), data!("random-fibonacci.8svx.f32"), 0.0);
    check(decode_svx(data!("random-exponential.8svx")), data!("random-exponential.8svx.f32"), 0.0);
    check(decode_voc(data!("random.voc")), data!("random.voc.f32"), 0.0);

    // Packed sound, more of it, silence with 8000 Hz, and two channels with the old settings
    let mut file = data!("random.voc")[..26].to_vec();
    for (kind, data) in [
        (1, &[131, 1, 0x80, 0x12, 0x34][..]),
        (2, &[0x56]),
        (3, &[9, 0, 131]),
        (8, &[0x83, 0xf0, 0, 1]),
        (1, &[0, 0, 0, 0xff, 0x80, 0x80]),
    ] {
        file.extend([kind, data.len() as u8, 0, 0]);
        file.extend(data);
    }
    let frames: Vec<Frame> = decode_voc(&file).into_iter().map(|frame| frame.unwrap()).collect();
    let shape = |frame: &Frame| (frame.sample_rate(), frame.speakers().len(), frame.len());
    let shapes: Vec<_> = frames.iter().map(shape).collect();
    assert_eq!(shapes, [(8000, 1, 5), (8000, 1, 2), (8000, 1, 10), (32282, 2, 2)]);
    let whole = decode_voc(&[&file[..26], &[1, 6, 0, 0, 131, 1, 0x80, 0x12, 0x34, 0x56]].concat());
    let together: Vec<f32> = frames[..2].iter().flat_map(Frame::to_interleaved).collect();
    assert_eq!(interleaved(whole), together);
    assert_eq!(frames[3].to_interleaved()[..3], [-1.0, 127.0 / 128.0, 0.0]);
}

#[test]
fn adpcm_starts_again_after_a_reset() {
    let speakers = [Speaker::FrontCenter];
    let mut decoder = adpcm::Decoder::new(adpcm::Format::Apple, 48000, &speakers).unwrap();
    // The second packet only has the upper bits of the last sample.
    let mut packets = [[0x19; 34], [0x11; 34]];
    packets[0][..2].copy_from_slice(&[0x10, 40]);
    let first = decoder.decode(&packets[0]).unwrap();
    let last = (first.channels()[0][63] * 32768.0) as i16;
    packets[1][..2].copy_from_slice(&(last & !0x7f).to_be_bytes());
    let after_another = decoder.decode(&packets[1]).unwrap();
    decoder.reset();
    let alone = decoder.decode(&packets[1]).unwrap();
    assert_ne!(after_another, alone);
    decoder.reset();
    assert_eq!(decoder.decode(&packets[1]).unwrap(), alone);
}

#[test]
fn wma_with_a_bitrate_that_is_not_possible() {
    // The numbers for this need more than 32 bits.
    let mut settings = wma_settings(0x161, 2, 1000, &[0, 0, 0, 0, 7, 0]);
    settings[8..12].copy_from_slice(&[0xff; 4]);
    let _ = wma::Decoder::new(&settings).map(|mut decoder| decoder.decode(&[0x55; 1000]));
}

#[test]
fn all_decoders_can_be_copied_shown_and_sent() {
    fn check<T: Clone + std::fmt::Debug + Send + Sync>() {}
    check::<ac3::Decoder>();
    check::<ac4::Decoder>();
    check::<ac4::Ac4File>();
    check::<adpcm::Decoder>();
    check::<alac::Decoder>();
    check::<dts::Decoder>();
    check::<dv::Decoder>();
    check::<ldac::Decoder>();
    check::<lpcm::DvdDecoder>();
    check::<mp1::Decoder>();
    check::<mp2::Decoder>();
    check::<mp3::Decoder>();
    check::<mp3::Mp3File>();
    check::<audio_tracer::pcm::Decoder>();
    check::<truehd::Decoder>();
    check::<tta::Decoder>();
    check::<vorbis::Decoder>();
    check::<vorbis::OggFile>();
    check::<wavpack::Decoder>();
    check::<wma::Decoder>();
    check::<wma::XmaFile>();
}

/// How often to damage each file. It takes more with `AUDIO_TRACER_ROUNDS`.
fn rounds() -> usize {
    std::env::var("AUDIO_TRACER_ROUNDS").map_or(200, |rounds| rounds.parse().unwrap())
}

/// Where the random numbers start. It can be changed with `AUDIO_TRACER_SEED`.
fn seed() -> u64 {
    std::env::var("AUDIO_TRACER_SEED").map_or(1, |seed| seed.parse().unwrap())
}

/// The checksum that TTA uses.
fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0, |sum, byte| {
        (0..8).fold(sum ^ u32::from(*byte), |sum, _| (sum >> 1) ^ (0xedb8_8320 * (sum & 1)))
    })
}

/// Makes the checksums of a TTA file right again. Without this, the decoder does not even begin.
fn repair_tta(file: &mut [u8]) {
    let repair = |part: &mut [u8]| {
        let (data, sum) = part.split_last_chunk_mut().unwrap();
        *sum = crc32(data).to_le_bytes();
    };
    let long = |bytes: &[u8]| u32::from_le_bytes(bytes.try_into().unwrap());
    let (rate, length) = (long(&file[10..14]), long(&file[14..18]));
    repair(&mut file[..22]);
    let packet_length = (u64::from(rate) * 256 / 245).max(1);
    let mut end = 22 + 4 * u64::from(length).div_ceil(packet_length) as usize + 4;
    if end > file.len() {
        return;
    }
    repair(&mut file[22..end]);
    for i in (22..end - 4).step_by(4) {
        let size = long(&file[i..i + 4]) as usize;
        if size < 4 || end + size > file.len() {
            return;
        }
        repair(&mut file[end..end + size]);
        end += size;
    }
}

#[test]
fn damaged_files_do_not_panic() {
    let mut random = Random(seed());
    for (decode, file) in FILES {
        for _ in 0..rounds() {
            let mut damaged = file.to_vec();
            for _ in 0..=random.below(30) {
                let position = random.below(damaged.len());
                damaged[position] ^= 1 << random.below(8);
            }
            damaged.truncate(damaged.len() - random.below(100));
            if damaged.starts_with(b"TTA1") {
                repair_tta(&mut damaged);
            }
            for frame in decode(&damaged).into_iter().flatten() {
                assert!(frame.channels().iter().flatten().all(|sample| sample.is_finite()));
            }
        }
    }
}

#[test]
fn random_packets_do_not_panic() {
    let mut random = Random(seed() + 1);
    let packets: Vec<_> = ogg::OggReader::new(data!("stereo.ogg")).map(Result::unwrap).collect();
    let (head, setup) = (packets[0].data.to_vec(), packets[2].data.to_vec());
    for _ in 0..rounds() {
        let mut packet: Vec<u8> = (0..2000).map(|_| random.below(256) as u8).collect();
        let mut head = head.clone();
        let mut setup = setup.clone();
        let position = random.below(head.len());
        head[position] ^= 1 << random.below(8);
        for _ in 0..random.below(3) {
            let position = random.below(setup.len());
            setup[position] = random.below(256) as u8;
        }
        if let Ok(mut decoder) = vorbis::Decoder::new(&head, &setup) {
            for _ in 0..4 {
                packet[0] &= 0xfe;
                let _ = decoder.decode(&packet);
                packet.rotate_left(7);
            }
        }
        let mut decoder = ac3::Decoder::new();
        for (start, version) in [(4, 8 << 3), (4, 16 << 3)] {
            packet[..start].copy_from_slice(&[0x0b, 0x77, 0x03, 0xe7]);
            packet[5] = version | packet[5] & 7;
            let _ = decoder.decode(&packet);
        }
        let mut decoder = dts::Decoder::new();
        for packing in [[0x7f, 0xfe, 0x80, 0x01], [0xfe, 0x7f, 0x01, 0x80]] {
            packet[..4].copy_from_slice(&packing);
            let _ = decoder.decode(&packet);
        }
        let mut decoder = mp2::Decoder::new();
        packet[0] = 0xff;
        packet[1] = 0xf4 | packet[1] & 9;
        let _ = decoder.decode(&packet);
        packet[1] |= 2;
        let _ = mp1::Decoder::new().decode(&packet);
        packet[1] = 0xe3 | packet[1] & 0x18;
        packet[2] &= 0x7f;
        let mut decoder = mp3::Decoder::new();
        for _ in 0..4 {
            // The number after the header is how much the frame needs of the ones before.
            packet[4] = random.below(2) as u8;
            let _ = decoder.decode(&packet);
        }
        let mut decoder = lpcm::DvdDecoder::new();
        for _ in 0..4 {
            let start = random.below(packet.len());
            let _ = decoder.decode(&packet[start..]);
            let mut packet = packet[start..].to_vec();
            if let Some(size) = packet.first_mut() {
                *size &= 7;
            }
            let _ = lpcm::decode_blu_ray(&packet);
        }
        let mut file = data!("random-dst.dff")[..200].to_vec();
        file.truncate(file.windows(4).position(|name| name == b"DSTF").unwrap());
        packet[0] = packet[0] & 0x7f | 0x80;
        file.extend(dff_part(b"DSTF", &packet));
        let _ = decode_dsd(&file);
        for code in 0x160..=0x163 {
            let mut own: Vec<u8> = (0..18).map(|_| random.below(256) as u8).collect();
            if random.below(4) > 0 {
                own[..2].copy_from_slice(&[[16, 0], [24, 0]][random.below(2)]);
            }
            let channels = random.below(9) as u16;
            let settings = wma_settings(code, channels, 16 << random.below(7), &own);
            if let Ok(mut decoder) = wma::Decoder::new(&settings) {
                // Some 0 bits let the decoder come further.
                let mut packet = packet.clone();
                packet[..random.below(40)].fill(0);
                let frames = (0..3).flat_map(|_| decoder.decode(&packet)).collect::<Vec<_>>();
                for frame in frames.into_iter().chain(decoder.finish()).flatten() {
                    assert!(frame.channels().iter().flatten().all(|sample| sample.is_finite()));
                }
            }
        }
        let mut settings = alac_packets(data!("random-stereo.alac"))[0].to_vec();
        let position = random.below(settings.len());
        settings[position] = random.below(256) as u8;
        if let Ok(mut decoder) = alac::Decoder::new(&settings) {
            packet[..3].copy_from_slice(&[0x20, 0, 0]);
            let _ = decoder.decode(&packet);
        }
        for (start, size, decode) in [
            (&b"FORM\0\0\0\0AIFCCOMM\0\0\0\x16"[..], 60, decode_aiff as Decode),
            (b".snd\0\0\0\x18", 200, decode_au),
            (b"caff\0\x01\0\0desc\0\0\0\0\0\0\0\x20", 300, decode_caf),
            (b"DSD \x0c\0\0\0\0\0\0\0fmt \x34\0\0\0\0\0\0\0", 300, decode_dsd),
        ] {
            let mut file = start.to_vec();
            file.extend(&packet[..size]);
            let _ = decode(&file);
        }
        let mut file = b"RIFF\0\0\0\0WAVEfmt \x28\0\0\0".to_vec();
        file.extend(&packet[..random.below(100)]);
        let position = 20 + random.below(4);
        file.resize(file.len().max(24), 0);
        file[position] = 0;
        let _ = decode_wav(&file);
    }
}

#[test]
fn sound_of_game_videos() {
    check(decode_game(data!("random-stereo.vmd")), data!("random-stereo.vmd.f32"), 0.0);
    check(decode_game(data!("random-mono.vmd")), data!("random-mono.vmd.f32"), 0.0);
    check(decode_game(data!("random-stereo.gdv")), data!("random-stereo.gdv.f32"), 0.0);
    check(decode_game(data!("random.avi")), data!("random.avi.f32"), 0.0);
    check(decode_game(data!("random.bmv")), data!("random.bmv.f32"), 0.0);
    check(decode_game(data!("random.paf")), data!("random.paf.f32"), 0.0);
    check(decode_game(data!("random.rl2")), data!("random.rl2.f32"), 0.0);
    check(decode_game(data!("random.vb")), data!("random.vb.f32"), 0.0);
    check(decode_game(data!("random-wc3.mve")), data!("random-wc3.mve.f32"), 0.0);
    check(decode_game(data!("random-stereo.znm")), data!("random-stereo.znm.f32"), 0.0);
}

#[test]
fn hcom() {
    check(decode_hcom(data!("random.hcom")), data!("random.hcom.f32"), 0.0);
}

#[test]
fn sound_of_games() {
    check(decode_game(data!("random-stereo.acm")), data!("random-stereo.acm.f32"), 0.0);
    check(decode_game(data!("random-ima.aud")), data!("random-ima.aud.f32"), 0.0);
    check(decode_game(data!("random-packed.aud")), data!("random-packed.aud.f32"), 0.0);
    check(decode_game(data!("random-8bit.sol")), data!("random-8bit.sol.f32"), 0.0);
    check(decode_game(data!("random-old.sol")), data!("random-old.sol.f32"), 0.0);
    check(decode_game(data!("random-16bit.sol")), data!("random-16bit.sol.f32"), 0.0);
    check(decode_game(data!("random-tracks.str")), data!("random-tracks.str.f32"), 0.0);
    check(decode_game(data!("random-maxis.xa")), data!("random-maxis.xa.f32"), 0.0);
    check(decode_game(data!("random-stereo.roq")), data!("random-stereo.roq.f32"), 0.0);
    check(decode_game(data!("random-mono.roq")), data!("random-mono.roq.f32"), 0.0);
    check(decode_game(data!("random-stereo.mve")), data!("random-stereo.mve.f32"), 0.0);
    check(decode_game(data!("random-stereo.thp")), data!("random-stereo.thp.f32"), 0.0);
    check(decode_game(data!("random.tun")), data!("random.tun.f32"), 0.0);
    check(decode_game(data!("random-alp.pcm")), data!("random-alp.pcm.f32"), 0.0);
    check(decode_game(data!("random.apm")), data!("random.apm.f32"), 0.0);
    check(decode_game(data!("random.apc")), data!("random.apc.f32"), 0.0);
    check(decode_game(data!("random-stereo.kvag")), data!("random-stereo.kvag.f32"), 0.0);
    check(decode_game(data!("random-mono.iss")), data!("random-mono.iss.f32"), 0.0);
    check(decode_game(data!("random-stereo.iss")), data!("random-stereo.iss.f32"), 0.0);
    check(decode_game(data!("random.smjpeg")), data!("random.smjpeg.f32"), 0.0);
    check(decode_game(data!("random-radp.rsd")), data!("random-radp.rsd.f32"), 0.0);
    check(decode_game(data!("random-tracks.4xm")), data!("random-tracks.4xm.f32"), 0.0);
    check(decode_game(data!("random-stereo.asf")), data!("random-stereo.asf.f32"), 0.0);
    check(decode_game(data!("random.ast")), data!("random.ast.f32"), 0.0);
    check(decode_game(data!("random-dtk.adp")), data!("random-dtk.adp.f32"), 0.0);
    check(decode_game(data!("random-stereo.bnk")), data!("random-stereo.bnk.f32"), 0.0);
    check(decode_game(data!("random-stereo.vqa")), data!("random-stereo.vqa.f32"), 0.0);
    check(decode_game(data!("random-old.dct")), data!("random-old.dct.f32"), 0.0);
    check(decode_game(data!("random-blocks.mad")), data!("random-blocks.mad.f32"), 0.0);
    check(decode_game(data!("random-blocks.vp6")), data!("random-blocks.vp6.f32"), 0.0);
    check(decode_game(data!("random-split.mad")), data!("random-split.mad.f32"), 0.0);
    check(decode_game(data!("random-eacs.tgv")), data!("random-eacs.tgv.f32"), 0.0);
    check(decode_game(data!("random-mulaw.tgq")), data!("random-mulaw.tgq.f32"), 0.0);
    check(decode_game(data!("random-sead.tgv")), data!("random-sead.tgv.f32"), 0.0);
    check(decode_game(data!("random-stereo.cdata")), data!("random-stereo.cdata.f32"), 0.0);

    let file = data!("random-tracks.str");
    let (first, second) = (GameFile::new(file).unwrap(), GameFile::with_track(file, 1).unwrap());
    assert_eq!((first.kind(), first.tracks()), (games::Kind::CdXa, 2));
    assert!(first.frames().ne(second.frames()));
    assert!(GameFile::with_track(file, 2).is_err());
    let other = GameFile::with_track(data!("random-tracks.4xm"), 1).unwrap();
    assert_eq!((other.tracks(), other.speakers().len(), other.frames().count()), (2, 1, 3));
    // Samples with 8 bits
    let mut wide = file[..2352].to_vec();
    wide[19] = 0x10;
    wide[24..][..18 * 128].fill(0);
    wide[24 + 16..][..4].copy_from_slice(&[0x40, 0, 0, 0xc0]);
    let frame = GameFile::new(&wide).unwrap().frames().next().unwrap().unwrap();
    let sound = frame.channels()[0].to_vec();
    assert_eq!((sound.len(), sound[0], sound[3 * 28]), (18 * 112, 0.5, -0.5));
}
