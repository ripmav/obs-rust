//! Raw CoreAudio / AudioToolbox / CoreFoundation C-API FFI (ADR 0005:
//! stdlib first — **no** `coreaudio-sys` / `core-foundation` crates; the
//! orchestrator's design note for this subtask). Only the calls the C
//! reference makes are declared; the type aliases mirror the SDK headers
//! (CoreAudio/CoreAudioTypes.h, CAAudioObject.h, CAAudioBasicDescription.h,
//! CAAudioProperties.h, AudioToolbox/AudioQueue.h, CAAudioQueue.h,
//! CoreFoundation/CFString.h, CFBase.h).
//!
//! The `#[link(name = ...)]` directives put the frameworks on the link
//! line (the wasapi backend's `ole32` precedent — nothing else in the dep
//! graph links them). `cargo check` does not link; the macOS CI job is the
//! link + runtime verifier (S-065 §8).

use std::os::raw::c_void;

// ------------------------------------------------------------ scalar types

/// C `OSStatus` (MacTypes.h — `SInt32`).
pub type OSStatus = i32;
/// C `noErr`.
pub const NO_ERR: OSStatus = 0;
/// C `AudioObjectID` / `AudioDeviceID` (CAAudioObject.h — `UInt32`).
pub type AudioObjectID = u32;
pub type AudioDeviceID = u32;
/// C `Float32` / `Float64` (MacTypes.h).
pub type Float32 = f32;
pub type Float64 = f64;
/// C `CFIndex` (CFBase.h — `long`; `isize` on every supported target).
pub type CFIndex = isize;
/// C `Boolean` (MacTypes.h — `unsigned char`).
pub type Boolean = u8;
/// C `CFStringRef` / `CFAllocatorRef` (CFBase.h — opaque pointers).
pub type CFStringRef = *const c_void;
pub type CFAllocatorRef = *const c_void;
/// C `CFStringEncoding` (CFString.h — `UInt32`).
pub type CFStringEncoding = u32;
/// C `kCFStringEncodingUTF8`.
pub const K_CF_STRING_ENCODING_UTF8: CFStringEncoding = 0x0800_0100;

/// C `AudioQueueRef` (CAAudioQueue.h — opaque pointer).
pub type AudioQueueRef = *mut c_void;
/// C `AudioQueueBuffer` (CAAudioQueue.h — the struct the allocate calls
/// hand out; `AudioQueueBufferRef` is a pointer to it).
#[repr(C)]
pub struct AudioQueueBuffer {
    /// C `mAudioDataByteSize`.
    pub m_audio_data_byte_size: u32,
    /// C `mAudioData`.
    pub m_audio_data: *mut u8,
    /// C `mPacketDescription`.
    pub m_packet_description: *const c_void,
    /// C `mUserData`.
    pub m_user_data: *mut c_void,
}
/// C `AudioQueueBufferRef`.
pub type AudioQueueBufferRef = *mut AudioQueueBuffer;
/// C `AudioQueueParameterID` / `AudioQueuePropertyID` (CAAudioQueue.h —
/// `UInt32`).
pub type AudioQueueParameterID = u32;
pub type AudioQueuePropertyID = u32;
/// C `AudioQueueValueType` (CAAudioQueue.h — `Float32`).
pub type AudioQueueValueType = Float32;
/// C `AudioQueueOutputCallback` (CAAudioQueue.h) — the buffer-completion
/// callback (`buffer_audio` in the C reference).
pub type AudioQueueOutputCallback = Option<
    unsafe extern "C" fn(
        user_data: *mut c_void,
        in_queue: AudioQueueRef,
        buffer: AudioQueueBufferRef,
    ),
>;

// ------------------------------------------------------------ FourCC values

/// C `FourCharCopy` (OSObjects.h): the big-endian FourCC packing.
pub const fn four_cc(a: u8, b: u8, c: u8, d: u8) -> u32 {
    ((a as u32) << 24) | ((b as u32) << 16) | ((c as u32) << 8) | (d as u32)
}

/// C `kAudioObjectSystemObject` (CAAudioObject.h).
pub const K_AUDIO_OBJECT_SYSTEM_OBJECT: AudioObjectID = 1;
/// C `kAudioObjectPropertyElementMain` (CAAudioObject.h — the renamed
/// `kAudioObjectPropertyElementMaster`).
pub const K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN: u32 = 0;
/// C `kAudioObjectPropertyScopeGlobal`.
pub const K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL: u32 = four_cc(b'g', b'l', b'o', b'b');
/// C `kAudioObjectPropertyScopeOutput`.
pub const K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT: u32 = four_cc(b'o', b'u', b't', b's');
/// C `kAudioHardwarePropertyDevices`.
pub const K_AUDIO_HARDWARE_PROPERTY_DEVICES: u32 = four_cc(b'd', b'n', b'u', b'm');
/// C `kAudioHardwarePropertyDefaultOutputDevice`.
pub const K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE: u32 = four_cc(b'd', b'f', b'l', b't');
/// C `kAudioHardwarePropertyDefaultSystemOutputDevice` (note: System —
/// S-065-R23).
pub const K_AUDIO_HARDWARE_PROPERTY_DEFAULT_SYSTEM_OUTPUT_DEVICE: u32 =
    four_cc(b'd', b's', b'o', b' ');
/// C `kAudioDevicePropertyStreams`.
pub const K_AUDIO_DEVICE_PROPERTY_STREAMS: u32 = four_cc(b's', b't', b'r', b'm');
/// C `kAudioDevicePropertyDeviceUID`.
pub const K_AUDIO_DEVICE_PROPERTY_DEVICE_UID: u32 = four_cc(b'u', b'i', b'd', b' ');
/// C `kAudioDevicePropertyDeviceNameCFString`.
pub const K_AUDIO_DEVICE_PROPERTY_DEVICE_NAME_CFSTRING: u32 = four_cc(b'l', b'n', b'a', b'm');

/// C `AudioObjectPropertyAddress` (CAAudioObject.h).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct AudioObjectPropertyAddress {
    /// C `mSelector`.
    pub m_selector: u32,
    /// C `mScope`.
    pub m_scope: u32,
    /// C `mElement`.
    pub m_element: u32,
}

/// C `AudioStreamBasicDescription` (CAAudioBasicDescription.h).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct AudioStreamBasicDescription {
    /// C `mSampleRate`.
    pub m_sample_rate: Float64,
    /// C `mFormatID`.
    pub m_format_id: u32,
    /// C `mFormatFlags`.
    pub m_format_flags: u32,
    /// C `mBytesPerPacket`.
    pub m_bytes_per_packet: u32,
    /// C `mFramesPerPacket`.
    pub m_frames_per_packet: u32,
    /// C `mBytesPerFrame`.
    pub m_bytes_per_frame: u32,
    /// C `mChannelsPerFrame`.
    pub m_channels_per_frame: u32,
    /// C `mBitsPerChannel`.
    pub m_bits_per_channel: u32,
    /// C `mReserved`.
    pub m_reserved: u32,
}

impl AudioStreamBasicDescription {
    /// The C designated-initializer shape of `audio_monitor_init`
    /// (S-065-R24 step 2) from the pure [`crate::device::Asbd`] fields.
    pub fn from_asbd(asbd: &crate::device::Asbd) -> Self {
        Self {
            m_sample_rate: asbd.sample_rate,
            m_format_id: asbd.format_id,
            m_format_flags: asbd.format_flags,
            m_bytes_per_packet: asbd.bytes_per_packet,
            m_frames_per_packet: asbd.frames_per_packet,
            m_bytes_per_frame: asbd.bytes_per_frame,
            m_channels_per_frame: asbd.channels_per_frame,
            m_bits_per_channel: asbd.bits_per_channel,
            m_reserved: 0,
        }
    }
}

// ------------------------------------------------------------- CoreAudio

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    /// C `AudioObjectGetPropertyDataSize` (CAAudioObject.h).
    pub fn AudioObjectGetPropertyDataSize(
        in_object_id: AudioObjectID,
        in_address: *const AudioObjectPropertyAddress,
        in_qualifier_data_size: u32,
        in_qualifier_data: *const c_void,
        out_data_size: *mut u32,
    ) -> OSStatus;

    /// C `AudioObjectGetPropertyData` (CAAudioObject.h).
    pub fn AudioObjectGetPropertyData(
        in_object_id: AudioObjectID,
        in_address: *const AudioObjectPropertyAddress,
        in_qualifier_data_size: u32,
        in_qualifier_data: *const c_void,
        io_data_size: *mut u32,
        out_data: *mut c_void,
    ) -> OSStatus;
}

// ----------------------------------------------------------- AudioToolbox

/// C `kAudioQueueParam_Volume` (CAAudioQueueParameters.h).
pub const K_AUDIO_QUEUE_PARAM_VOLUME: AudioQueueParameterID = 1;
/// C `kAudioQueueProperty_CurrentDevice` (CAAudioQueueProperties.h).
pub const K_AUDIO_QUEUE_PROPERTY_CURRENT_DEVICE: AudioQueuePropertyID = 1;

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    /// C `AudioQueueNewOutput` (CAudioQueue.h).
    pub fn AudioQueueNewOutput(
        in_format: *const AudioStreamBasicDescription,
        in_queue_output_callback: AudioQueueOutputCallback,
        in_user_data: *mut c_void,
        in_callback_runloop: *const c_void,
        in_callback_runloop_mode: *const c_void,
        in_queue_flags: u32,
        out_queue: *mut AudioQueueRef,
    ) -> OSStatus;

    /// C `AudioQueueDispose` (CAudioQueue.h).
    pub fn AudioQueueDispose(in_queue: AudioQueueRef, in_immediate: Boolean) -> OSStatus;

    /// C `AudioQueueStart` (CAudioQueue.h).
    pub fn AudioQueueStart(in_queue: AudioQueueRef, in_start_time: *const c_void) -> OSStatus;

    /// C `AudioQueueStop` (CAudioQueue.h).
    pub fn AudioQueueStop(in_queue: AudioQueueRef, in_immediate: Boolean) -> OSStatus;

    /// C `AudioQueuePause` (CAudioQueue.h).
    pub fn AudioQueuePause(in_queue: AudioQueueRef) -> OSStatus;

    /// C `AudioQueueEnqueueBuffer` (CAudioQueue.h).
    pub fn AudioQueueEnqueueBuffer(
        in_queue: AudioQueueRef,
        in_buffer: AudioQueueBufferRef,
        in_num_packet_descriptions: u32,
        in_packet_descriptions: *const c_void,
    ) -> OSStatus;

    /// C `AudioQueueFreeBuffer` (CAudioQueue.h).
    pub fn AudioQueueFreeBuffer(
        in_queue: AudioQueueRef,
        in_buffer: AudioQueueBufferRef,
    ) -> OSStatus;

    /// C `AudioQueueAllocateBuffer` (CAudioQueue.h).
    pub fn AudioQueueAllocateBuffer(
        in_queue: AudioQueueRef,
        in_byte_size: u32,
        out_buffer: *mut AudioQueueBufferRef,
    ) -> OSStatus;

    /// C `AudioQueueSetParameter` (CAudioQueue.h).
    pub fn AudioQueueSetParameter(
        in_queue: AudioQueueRef,
        in_param_id: AudioQueueParameterID,
        in_value: AudioQueueValueType,
    ) -> OSStatus;

    /// C `AudioQueueSetProperty` (CAudioQueue.h).
    pub fn AudioQueueSetProperty(
        in_queue: AudioQueueRef,
        in_property_id: AudioQueuePropertyID,
        in_data: *const c_void,
        in_data_size: u32,
    ) -> OSStatus;
}

// --------------------------------------------------------- CoreFoundation

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    /// C `CFStringCreateWithBytes` (CFString.h).
    pub fn CFStringCreateWithBytes(
        alloc: CFAllocatorRef,
        bytes: *const u8,
        num_bytes: CFIndex,
        encoding: CFStringEncoding,
        is_external_representation: Boolean,
    ) -> CFStringRef;

    /// C `CFStringGetLength` (CFString.h).
    pub fn CFStringGetLength(the_string: CFStringRef) -> CFIndex;

    /// C `CFStringGetCString` (CFString.h).
    pub fn CFStringGetCString(
        the_string: CFStringRef,
        buffer: *mut i8,
        buffer_size: CFIndex,
        encoding: CFStringEncoding,
    ) -> Boolean;

    /// C `CFRelease` (CFBase.h).
    pub fn CFRelease(cf: *const c_void);
}
