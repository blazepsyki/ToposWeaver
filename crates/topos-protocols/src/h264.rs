// SPDX-License-Identifier: MIT OR Apache-2.0

//! Windows에 들어 있는 해독기(Media Foundation)로 RDP의 H.264 화면을 풉니다.
//!
//! Windows N에는 `mfplat.dll`이 없습니다. 링크하면 앱이 켜지지 않으므로 쓸 때 불러오고, 없으면 해독기도
//! 없는 것으로 봅니다.

use std::mem::ManuallyDrop;
use std::sync::OnceLock;

use ironrdp_egfx::decode::{DecodedFrame, DecoderError, DecoderResult, H264Decoder, Yuv420Frame};
use ironrdp_egfx::pdu::{avc_to_annex_b_into, is_avc_format};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoIncrementMTAUsage};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{HRESULT, Interface, PCSTR, Result, s, w};

/// 시험에서 H.264를 실제로 받았는지 봅니다.
#[cfg(test)]
pub(crate) static DECODED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// `size` 크기의 화면을 풀 해독기입니다. 화면이 너무 크거나 이 컴퓨터에 해독기가 없으면 `None`입니다.
pub fn decoder(size: (u16, u16)) -> Option<Box<dyn H264Decoder>> {
    if size.0 > MAX_SIZE.0 || size.1 > MAX_SIZE.1 {
        log::info!("[RDP] 화면이 커서 H.264를 쓰지 않습니다: {size:?}");
        return None;
    }
    Some(Box::new(Decoder::new()?))
}

/// 이 해독기가 풀 수 있는 가장 큰 화면입니다. Windows 문서에 있는 값입니다.
pub const MAX_SIZE: (u16, u16) = (4096, 2304);

type Found = unsafe extern "system" fn() -> isize;
type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type Create = unsafe extern "system" fn(*mut *mut core::ffi::c_void) -> HRESULT;
type CreateSized = unsafe extern "system" fn(u32, *mut *mut core::ffi::c_void) -> HRESULT;

/// `mfplat.dll`에서 쓰는 함수입니다.
struct Platform {
    media_type: Create,
    sample: Create,
    buffer: CreateSized,
}

impl Platform {
    fn get() -> Option<&'static Self> {
        static PLATFORM: OnceLock<Option<Platform>> = OnceLock::new();
        let load = || unsafe { Self::load() }.inspect_err(|e| log::warn!("[RDP] Media Foundation이 없습니다: {e}"));
        PLATFORM.get_or_init(|| load().ok()).as_ref()
    }

    unsafe fn load() -> Result<Self> {
        unsafe {
            let dll = LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
            let find = |name: PCSTR| GetProcAddress(dll, name).ok_or_else(windows::core::Error::from_thread);
            let startup = std::mem::transmute::<Found, Startup>(find(s!("MFStartup"))?);
            // 작업을 옮겨 다니는 tokio 스레드에서 COM을 쓸 수 있게 앱이 끝날 때까지 MTA를 유지합니다.
            CoIncrementMTAUsage()?;
            startup(MF_VERSION, MFSTARTUP_LITE).ok()?;
            Ok(Self {
                media_type: std::mem::transmute::<Found, Create>(find(s!("MFCreateMediaType"))?),
                sample: std::mem::transmute::<Found, Create>(find(s!("MFCreateSample"))?),
                buffer: std::mem::transmute::<Found, CreateSized>(find(s!("MFCreateMemoryBuffer"))?),
            })
        }
    }

    fn create<T: Interface>(create: impl FnOnce(*mut *mut core::ffi::c_void) -> HRESULT) -> Result<T> {
        let mut object = std::ptr::null_mut();
        create(&mut object).ok()?;
        Ok(unsafe { T::from_raw(object) })
    }

    /// `size`바이트를 담을 수 있는 표본입니다.
    fn sample(&self, size: u32) -> Result<(IMFSample, IMFMediaBuffer)> {
        let sample: IMFSample = Self::create(|out| unsafe { (self.sample)(out) })?;
        let buffer: IMFMediaBuffer = Self::create(|out| unsafe { (self.buffer)(size, out) })?;
        unsafe { sample.AddBuffer(&buffer)? };
        Ok((sample, buffer))
    }
}

/// 버퍼의 내용을 넘겨줍니다. `len`이 없으면 들어 있는 만큼입니다.
fn with_bytes<T>(buffer: &IMFMediaBuffer, len: Option<usize>, f: impl FnOnce(&mut [u8]) -> T) -> Result<T> {
    let (mut data, mut max, mut current) = (std::ptr::null_mut(), 0, 0);
    unsafe { buffer.Lock(&mut data, Some(&mut max), Some(&mut current))? };
    let len = len.unwrap_or(current as usize).min(max as usize);
    let result = f(unsafe { std::slice::from_raw_parts_mut(data, len) });
    unsafe { buffer.Unlock()? };
    Ok(result)
}

/// 풀린 그림이 놓인 모양입니다. 밝기(Y) 다음에 U와 V가 차례로 오며, 폭과 높이는 16의 배수입니다.
struct Output {
    width: u16,
    height: u16,
    stride: usize,
    sample: IMFSample,
    buffer: IMFMediaBuffer,
}

struct Decoder {
    platform: &'static Platform,
    transform: IMFTransform,
    output: Option<Output>,
    annex_b: Vec<u8>,
    time: i64,
}

// MTA에서 만든 객체이며 한 번에 한 스레드만 씁니다.
unsafe impl Send for Decoder {}

impl Decoder {
    fn new() -> Option<Self> {
        let platform = Platform::get()?;
        let transform = unsafe { Self::start(platform) };
        let transform = transform.inspect_err(|e| log::warn!("[RDP] H.264 해독기를 쓸 수 없습니다: {e}")).ok()?;
        Some(Self { platform, transform, output: None, annex_b: Vec::new(), time: 0 })
    }

    unsafe fn start(platform: &Platform) -> Result<IMFTransform> {
        unsafe {
            let transform: IMFTransform = CoCreateInstance(&CMSH264DecoderMFT, None, CLSCTX_INPROC_SERVER)?;
            // 뒤에 올 그림을 기다리지 않고 받은 그림을 바로 내놓게 합니다.
            transform.GetAttributes()?.SetUINT32(&MF_LOW_LATENCY, 1)?;
            let input: IMFMediaType = Platform::create(|out| (platform.media_type)(out))?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            transform.SetInputType(0, &input, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(transform)
        }
    }

    /// 화면 크기를 알게 되거나 바뀌면 출력 형식과 버퍼를 다시 정합니다.
    fn choose_output(&mut self) -> Result<()> {
        for index in 0.. {
            let kind = unsafe { self.transform.GetOutputAvailableType(0, index)? };
            if unsafe { kind.GetGUID(&MF_MT_SUBTYPE)? } != MFVideoFormat_IYUV {
                continue;
            }
            unsafe { self.transform.SetOutputType(0, &kind, 0)? };
            let size = unsafe { kind.GetUINT64(&MF_MT_FRAME_SIZE)? };
            let (width, height) = ((size >> 32) as u16, size as u16);
            let stride = unsafe { kind.GetUINT32(&MF_MT_DEFAULT_STRIDE) }.unwrap_or(width.into()) as usize;
            let needed = unsafe { self.transform.GetOutputStreamInfo(0)? }.cbSize;
            let (sample, buffer) = self.platform.sample(needed)?;
            log::info!("[RDP] H.264 화면: {width}x{height}");
            self.output = Some(Output { width, height, stride, sample, buffer });
            return Ok(());
        }
        unreachable!("목록이 끝나면 오류로 돌아갑니다")
    }

    fn feed(&mut self, data: &[u8]) -> Result<()> {
        let (sample, buffer) = self.platform.sample(data.len() as u32)?;
        with_bytes(&buffer, Some(data.len()), |out| out.copy_from_slice(data))?;
        unsafe {
            buffer.SetCurrentLength(data.len() as u32)?;
            sample.SetSampleTime(self.time)?;
            self.time += 1;
            self.transform.ProcessInput(0, &sample, 0)
        }
    }

    /// 풀린 그림이 있으면 `out`에 넣습니다.
    fn take(&mut self, out: &mut Yuv420Frame) -> Result<bool> {
        let mut found = false;
        loop {
            let sample = self.output.as_ref().map(|o| o.sample.clone());
            if let Some(output) = &self.output {
                unsafe { output.buffer.SetCurrentLength(0)? };
            }
            let mut result = [MFT_OUTPUT_DATA_BUFFER { pSample: ManuallyDrop::new(sample), ..Default::default() }];
            let status = unsafe { self.transform.ProcessOutput(0, &mut result, &mut 0) };
            let [result] = result;
            drop((ManuallyDrop::into_inner(result.pSample), ManuallyDrop::into_inner(result.pEvents)));
            match status {
                Ok(()) => found |= self.read(out)?,
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(found),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE || e.code() == MF_E_TRANSFORM_TYPE_NOT_SET => {
                    self.choose_output()?;
                }
                Err(e) => return Err(e),
            }
        }
    }

    fn read(&self, out: &mut Yuv420Frame) -> Result<bool> {
        let Some(Output { width, height, stride, buffer, .. }) = &self.output else { return Ok(false) };
        with_bytes(buffer, None, |data| {
            let luma = stride * usize::from(*height);
            let chroma = luma / 4;
            let planes = (data.get(..luma), data.get(luma..luma + chroma), data.get(luma + chroma..luma + chroma * 2));
            let (Some(y), Some(u), Some(v)) = planes else { return false };
            out.refill(*width, *height, y, *stride, u, v, stride / 2).is_ok()
        })
    }
}

fn failed(e: windows::core::Error) -> DecoderError {
    DecoderError::new("Media Foundation", e)
}

impl H264Decoder for Decoder {
    fn decode(&mut self, data: &[u8]) -> DecoderResult<DecodedFrame> {
        Ok(self.decode_yuv420(data)?.to_rgba())
    }

    fn decode_yuv420(&mut self, data: &[u8]) -> DecoderResult<Yuv420Frame> {
        let mut out = Yuv420Frame::default();
        self.decode_yuv420_into(data, &mut out)?;
        Ok(out)
    }

    fn decode_yuv420_into(&mut self, data: &[u8], out: &mut Yuv420Frame) -> DecoderResult<()> {
        let mut annex_b = std::mem::take(&mut self.annex_b);
        let data = if is_avc_format(data) {
            avc_to_annex_b_into(data, &mut annex_b);
            &annex_b
        } else {
            data
        };
        let result = self.feed(data).and_then(|()| self.take(out));
        self.annex_b = annex_b;
        // AVC444는 받은 순서대로 두 그림을 짝지으므로 앞 그림을 대신 돌려주면 안 됩니다.
        #[cfg(test)]
        DECODED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        result.map_err(failed)?.then_some(()).ok_or_else(|| DecoderError::msg("no picture yet"))
    }

    fn supports_yuv420(&self) -> bool {
        true
    }

    fn reset(&mut self) {
        let _ = unsafe { self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// H.264 규격의 문법대로 비트를 씁니다. 시험용 영상을 만들 때 씁니다.
    #[derive(Default)]
    struct Bits(Vec<bool>);

    impl Bits {
        fn u(mut self, value: u32, count: u32) -> Self {
            self.0.extend((0..count).rev().map(|i| value >> i & 1 == 1));
            self
        }

        fn ue(self, value: u32) -> Self {
            let bits = 32 - (value + 1).leading_zeros();
            self.u(value + 1, bits * 2 - 1)
        }

        fn align(mut self) -> Self {
            self.0.resize(self.0.len().next_multiple_of(8), false);
            self
        }

        /// NAL 단위로 묶습니다. 0이 이어지는 곳에는 구분 바이트를 넣습니다.
        fn nal(self, header: u8) -> Vec<u8> {
            let bits = self.u(1, 1).align().0;
            let mut out = vec![0, 0, 0, 1, header];
            let mut zeros = 0;
            for byte in bits.chunks(8).map(|b| b.iter().fold(0, |n, bit| n << 1 | u8::from(*bit))) {
                if zeros == 2 && byte <= 3 {
                    out.push(3);
                    zeros = 0;
                }
                zeros = if byte == 0 { zeros + 1 } else { 0 };
                out.push(byte);
            }
            out
        }
    }

    const BLOCKS: u32 = 4;

    fn parameters() -> Vec<u8> {
        // Baseline, 화면은 가로세로 4개의 매크로블록이며 그림의 순서는 받은 순서와 같습니다.
        let sps = Bits::default().u(66, 8).u(0xc0, 8).u(30, 8).ue(0).ue(0).ue(2).ue(1).u(0, 1);
        let sps = sps.ue(BLOCKS - 1).ue(BLOCKS - 1).u(1, 1).u(1, 1).u(0, 1).u(0, 1);
        let pps = Bits::default().ue(0).ue(0).u(0, 2).ue(0).ue(0).ue(0).u(0, 1).u(0, 2).ue(0).ue(0).ue(0).u(0, 3);
        [sps.nal(0x67), pps.nal(0x68)].concat()
    }

    /// 압축하지 않은 매크로블록으로만 만든 그림입니다. 밝기는 `luma`부터 매크로블록마다 1씩 커집니다.
    fn key_frame(luma: u32) -> Vec<u8> {
        // 슬라이스 머리: 위치, 종류(I), pps, frame_num, idr_pic_id, 참조 표시 2개, 양자화 차이
        let mut bits = Bits::default().ue(0).ue(7).ue(0).u(0, 4).ue(0).u(0, 2).ue(0);
        for block in 0..BLOCKS * BLOCKS {
            bits = bits.ue(25).align();
            for (value, count) in [(luma + block, 256), (90, 64), (160, 64)] {
                bits = (0..count).fold(bits, |bits, _| bits.u(value, 8));
            }
        }
        [parameters(), bits.nal(0x65)].concat()
    }

    /// 앞 그림과 같은 그림입니다.
    fn same_frame(number: u32) -> Vec<u8> {
        let bits = Bits::default().ue(0).ue(5).ue(0).u(number, 4).u(0, 1).u(0, 1).u(0, 1).ue(0);
        bits.ue(BLOCKS * BLOCKS).nal(0x41)
    }

    fn luma(picture: &Yuv420Frame) -> (u8, u8) {
        (picture.luma_row(0).unwrap()[0], picture.luma_row(63).unwrap()[63])
    }

    #[test]
    fn every_input_returns_its_own_picture() {
        // GitHub의 Windows Server처럼 해독기가 없는 컴퓨터에서는 시험할 것이 없습니다.
        let Some(mut decoder) = Decoder::new() else { return };
        let picture = decoder.decode_yuv420(&key_frame(30)).unwrap();
        assert_eq!((picture.width(), picture.height()), (64, 64));
        assert_eq!((luma(&picture), picture.u_row(31).unwrap()[31], picture.v_row(0).unwrap()[0]), ((30, 45), 90, 160));
        for number in 1..4 {
            assert_eq!(luma(&decoder.decode_yuv420(&same_frame(number)).unwrap()), (30, 45));
        }
        assert_eq!(luma(&decoder.decode_yuv420(&key_frame(100)).unwrap()), (100, 115));
        // 새 영상이 시작돼도 앞 영상의 그림이 섞이지 않습니다.
        decoder.reset();
        assert_eq!(luma(&decoder.decode_yuv420(&key_frame(200)).unwrap()), (200, 215));
        assert!(decoder.decode_yuv420(&[1, 2, 3, 4, 5]).is_err());
    }
}
