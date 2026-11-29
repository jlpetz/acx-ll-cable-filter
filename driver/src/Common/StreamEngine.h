#pragma once

#include "savedata.h"
#include "tonegenerator.h"
#include "WaveReader.h"
#include "SimPeakMeter.h"
#include "keyworddetector.h"

#define HNSTIME_PER_MILLISECOND 10000

#define MAX_PACKET_COUNT 2

#define DEFAULT_FREQUENCY 220
#define LOOPBACK_FREQUENCY 500

// noise-filter (TODO 19): the loopback pair's timing.
// The capture side reads this far behind the render side's presentation time line: the budget for a render timer that fires
// late while the capture timer is on time (high-resolution timers fire late, never early; up to about 1 ms per Learn as the
// base study read it; spike check 5 measures it on the box). The capture side adds one frame for integer rounding.
#define LOOPBACK_LAG_HNS        (1 * HNSTIME_PER_MILLISECOND)
// A render time line that moves later by up to this much (resume, a late timer's glitch adjustment) keeps its ring run and
// zeros the gap; a longer move starts a new run.
#define LOOPBACK_MAX_GAP_HNS    (100 * HNSTIME_PER_MILLISECOND)

// Stream callbacks shared between Capture and Render

VOID
EvtStreamDestroy(
    _In_ WDFOBJECT Object
);

PAGED_CODE_SEG
NTSTATUS
EvtStreamGetHwLatency(
    _In_ ACXSTREAM Stream,
    _Out_ ULONG* FifoSize,
    _Out_ ULONG* Delay
);

PAGED_CODE_SEG
NTSTATUS
EvtStreamAllocateRtPackets(
    _In_ ACXSTREAM Stream,
    _In_ ULONG PacketCount,
    _In_ ULONG PacketSize,
    _Out_ PACX_RTPACKET* Packets
);

PAGED_CODE_SEG
VOID
EvtStreamFreeRtPackets(
    _In_ ACXSTREAM Stream,
    _In_ PACX_RTPACKET Packets,
    _In_ ULONG PacketCount
);

PAGED_CODE_SEG
NTSTATUS
EvtStreamPrepareHardware(
    _In_ ACXSTREAM Stream
);

PAGED_CODE_SEG
NTSTATUS
EvtStreamReleaseHardware(
    _In_ ACXSTREAM Stream
);

PAGED_CODE_SEG
NTSTATUS
EvtStreamRun(
    _In_ ACXSTREAM Stream
);

PAGED_CODE_SEG
NTSTATUS
EvtStreamPause(
    _In_ ACXSTREAM Stream
);

PAGED_CODE_SEG
NTSTATUS
EvtStreamAssignDrmContentId(
    _In_ ACXSTREAM      Stream,
    _In_ ULONG          DrmContentId,
    _In_ PACXDRMRIGHTS  DrmRights
);

PAGED_CODE_SEG
NTSTATUS
EvtStreamGetCurrentPacket(
    _In_ ACXSTREAM          Stream,
    _Out_ PULONG            CurrentPacket
);

PAGED_CODE_SEG
NTSTATUS
EvtStreamGetPresentationPosition(
    _In_ ACXSTREAM          Stream,
    _Out_ PULONGLONG        PositionInBlocks,
    _Out_ PULONGLONG        QPCPosition
);

//
// noise-filter (TODO 19): the loopback pair's creation-time format check (StreamEngine.cpp). A circuit's
// EvtCircuitCreateStream calls LoopbackStreamOpen before it creates the stream; the stream engine takes the record over
// (CStreamEngine::LoopbackAdoptOpen) and its destructor gives it back with LoopbackStreamClose.
//

// The loopback ring of the device a circuit belongs to, or NULL.
__drv_maxIRQL(DISPATCH_LEVEL)
PLOOPBACK_RING
LoopbackRingOfCircuit(
    _In_    ACXCIRCUIT          Circuit
);

// noise-filter (TODO 19, the per-cable design, section 5): the cable of the device a circuit belongs to, or NULL. The same
// context as LoopbackRingOfCircuit's: the cable's Ring.Loopback is that loopback ring.
__drv_maxIRQL(DISPATCH_LEVEL)
PNF_CABLE
CableOfCircuit(
    _In_    ACXCIRCUIT          Circuit
);

// A stream format's loopback fields (Valid left FALSE: it needs the packet size, known only at Run).
__drv_maxIRQL(DISPATCH_LEVEL)
VOID
LoopbackFormatOf(
    _In_    ACXDATAFORMAT       DataFormat,
    _Out_   PLOOPBACK_FORMAT    Format
);

// noinline (both): called from PAGE code (the circuits' EvtCircuitCreateStream, the stream engine's destructor) and they
// take the ring's spin lock. Inlined into a PAGE function, the locked region would be pageable code running at
// DISPATCH_LEVEL (a bugcheck once paged out, and at once under Driver Verifier).
//
// Counts a stream in on its circuit (Render: the render circuit, else the capture circuit), or refuses it with
// STATUS_NOT_SUPPORTED while the other circuit has a stream open in a different format.
__declspec(noinline)
__drv_maxIRQL(DISPATCH_LEVEL)
NTSTATUS
LoopbackStreamOpen(
    _In_    PLOOPBACK_RING          Ring,
    _In_    BOOLEAN                 Render,
    _In_    const LOOPBACK_FORMAT * Format
);

__declspec(noinline)
__drv_maxIRQL(DISPATCH_LEVEL)
VOID
LoopbackStreamClose(
    _In_    PLOOPBACK_RING          Ring,
    _In_    BOOLEAN                 Render,
    _In_    const LOOPBACK_FORMAT * Format
);

//
// noise-filter (TODO 19, spike check 4): the capture circuit's creation-time checks, the loopback's and the app ring's, in one
// step under both locks of the stream's cable (Cable.h has the order). Refuses (STATUS_NOT_SUPPORTED) a format other than
// 48 kHz float32 stereo while the cable's app ring is attached, counted in RefusedCaptureOpens; else LoopbackStreamOpen's check
// and record on the cable's loopback ring (Cable->Ring.Loopback), and a stream in another format counted in
// OtherFormatCaptureOpens, which ATTACH refuses while it isn't 0. STATUS_INVALID_DEVICE_STATE with no cable. CaptureStreamClose
// gives both records back. noinline for the reason above.
//
__declspec(noinline)
__drv_maxIRQL(DISPATCH_LEVEL)
NTSTATUS
CaptureStreamOpen(
    _In_opt_    PNF_CABLE               Cable,
    _In_        const LOOPBACK_FORMAT * Format
);

__declspec(noinline)
__drv_maxIRQL(DISPATCH_LEVEL)
VOID
CaptureStreamClose(
    _In_opt_    PNF_CABLE               Cable,
    _In_        const LOOPBACK_FORMAT * Format
);


class CStreamEngine
{
public:
    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    AllocateRtPackets(
        _In_    ULONG           PacketCount,
        _In_    ULONG           PacketSize,
        _Out_   PACX_RTPACKET * Packets
        );

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    VOID
    FreeRtPackets(
        _Frees_ptr_ PACX_RTPACKET   Packets,
        _In_        ULONG           PacketCount
        );

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    PrepareHardware();

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    ReleaseHardware();

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    Run();

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    Pause();

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    GetPresentationPosition(
        _Out_   PULONGLONG      PositionInBlocks,
        _Out_   PULONGLONG      QPCPosition
        );

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    GetLinearBufferPosition(
        _Out_   PULONGLONG  Position
        );

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    SetCurrentWritePosition(
        _In_    ULONG   Position
        );

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    SetLastBufferPosition(
        _In_    ULONG   Position
        );

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    GetCurrentPacket(
        _Out_ PULONG CurrentPacket
        );

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    GetHWLatency(
        _Out_   ULONG         * FifoSize, 
        _Out_   ULONG         * Delay
        );

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    AssignDrmContentId(
        _In_ ULONG          DrmContentId,
        _In_ PACXDRMRIGHTS  DrmRights
        );

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    CSimPeakMeter *
    GetPeakMeter();

    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    CStreamEngine(
        _In_    ACXSTREAM       Stream, 
        _In_    ACXDATAFORMAT   StreamFormat,
        _In_    BOOL            Offload,
        _In_opt_    CSimPeakMeter   *CircuitPeakmeter
        );

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    ~CStreamEngine();

    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    VOID
    SetFrequency(
        _In_    DWORD           ToneFrequency 
        )
    {
        PAGED_CODE();

        m_ToneFrequency = ToneFrequency;
    }

    // noise-filter (TODO 19): takes over the record LoopbackStreamOpen (Render) or CaptureStreamOpen made for this stream; the
    // destructor gives it back.
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    VOID
    LoopbackAdoptOpen(
        _In_opt_ PLOOPBACK_RING         Ring,
        _In_    BOOLEAN                 Render,
        _In_    const LOOPBACK_FORMAT * Format
        );

protected:
    // Start the packet timeline before arming its first timer. Render also publishes any pre-roll at this anchor.
    __drv_maxIRQL(DISPATCH_LEVEL)
    virtual VOID BeginRunClock();

    PVOID               m_Packets[MAX_PACKET_COUNT];
    ULONG               m_PacketsCount;
    ULONG               m_PacketSize;
    ULONG               m_FirstPacketOffset;
    WDFTIMER            m_NotificationTimer;
    ACX_STREAM_STATE    m_CurrentState;
    // noise-filter (TODO 19, Astra's recheck 2026-11-23): packets completed since Stop, 64-bit. The sample's 32-bit count
    // wrapped after 2^32 packets (99.4 days at 96 frames, 132.6 at 128) and the schedule, position and every pass's ring
    // place jumped back with it. ACX's own packet numbers are 32-bit: they take its low 32 bits (GetCurrentPacket,
    // GetCapturePacket) and compare by difference (SetRenderPacket).
    ULONGLONG           m_CurrentPacket;
    ULONGLONG           m_Position;
    ACXSTREAM           m_Stream;
    ACXDATAFORMAT       m_StreamFormat;
    ULONGLONG           m_StartTime;
    ULONGLONG           m_StartPosition;
    ULONGLONG           m_GlitchAdjust;
    LARGE_INTEGER       m_PerformanceCounterFrequency;
    LARGE_INTEGER       m_LastPacketStart;  // a capture stream's latest completed packet's start (PacketStartQpc)
    DWORD               m_ToneFrequency;
    BOOL                m_Offload;
    CSimPeakMeter       m_PeakMeter;
    CSimPeakMeter*      m_pCircuitPeakmeter;

    // noise-filter (TODO 19): the device's loopback ring and this stream's place on its time line.
    PLOOPBACK_RING      m_Loopback;         // in the WDFDEVICE's context; NULL if the device has none
    // noise-filter (TODO 19, the per-cable design): the device's cable (its app ring, timer statistics and trace), in the same
    // context as m_Loopback (m_Cable->Ring.Loopback == m_Loopback); NULL if the device has none.
    PNF_CABLE           m_Cable;
    LOOPBACK_FORMAT     m_LbFormat;         // this stream's format, snapshotted at Run
    ULONG               m_LbPacketFrames;   // m_PacketSize in frames
    ULONG               m_LbRingFrames;     // LOOPBACK_RING_BYTES in frames
    ULONGLONG           m_LbAnchor;         // ring frame of this stream's byte position 0 on its current time line
    BOOLEAN             m_LbAnchorValid;
    BOOLEAN             m_LbOpen;           // this stream holds an open record (LoopbackAdoptOpen)
    PLOOPBACK_RING      m_LbOpenRing;       // the loopback ring it is counted open in (a capture stream: its cable's)
    BOOLEAN             m_LbOpenRender;
    LOOPBACK_FORMAT     m_LbOpenFormat;

    // noise-filter (TODO 19, spike check 5): the timer statistics (AppRing.h), its cable's.
    ULONG               m_StatsKind;        // NF_VMIC_KIND_RENDER or NF_VMIC_KIND_CAPTURE: the NF_VMIC_STREAM_STATS it counts in
    ULONGLONG           m_ArmedHns;         // the time ScheduleNextPass armed the timer for (its schedule's 100 ns units)
    // noise-filter (TODO 19): the stream's serial in the event logs (NF_VMIC_EVENT.Stream), given at creation.
    ULONG               m_Serial;

    static
    __drv_maxIRQL(DISPATCH_LEVEL)
    _Function_class_(EVT_WDF_TIMER)
    VOID s_EvtStreamPassCallback(
        _In_    WDFTIMER        Timer
        );

    // This is run every time the stream timer fires
    virtual
    __drv_maxIRQL(DISPATCH_LEVEL)
    VOID
    StreamPassCallback();

    virtual
    __drv_maxIRQL(DISPATCH_LEVEL)
    VOID
    ScheduleNextPass();

    // noise-filter (TODO 19): the position at Qpc, one clock reading the caller took (so GetPresentationPosition can report
    // that same reading as the position's QPC).
    virtual
    __drv_maxIRQL(DISPATCH_LEVEL)
    VOID
    UpdatePosition(
        _In_    LARGE_INTEGER   Qpc
        );

    // noise-filter (TODO 19): one QPC reading in 100 ns units (StreamEngine.cpp says why it takes a snapshot).
    __drv_maxIRQL(DISPATCH_LEVEL)
    ULONGLONG
    QpcToHns(
        _In_    LARGE_INTEGER   Qpc
        );

    // noise-filter (TODO 19): QpcToHns's inverse, to the tick below.
    __drv_maxIRQL(DISPATCH_LEVEL)
    ULONGLONG
    HnsToQpc(
        _In_    ULONGLONG       Hns
        );

    // noise-filter (TODO 19): a packet's start on the stream's time line (its deadline less a packet), as a QPC
    // (StreamPassCallback says why).
    __drv_maxIRQL(DISPATCH_LEVEL)
    ULONGLONG
    PacketStartQpc(
        _In_    ULONGLONG       Packet
        );

    virtual
    __drv_maxIRQL(DISPATCH_LEVEL)
    ULONG
    GetBytesPerSecond();

    virtual
    __drv_maxIRQL(DISPATCH_LEVEL)
    VOID
    ProcessPacket() = 0;

    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    VOID
    LoopbackSetFormat();

    __drv_maxIRQL(DISPATCH_LEVEL)
    ULONGLONG
    LoopbackAnchor();
};

class CRenderStreamEngine : public CStreamEngine
{
public:
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    CRenderStreamEngine(
        _In_    ACXSTREAM       Stream,
        _In_    ACXDATAFORMAT   StreamFormat,
        _In_    BOOL            Offload,
        _In_    CSimPeakMeter   *CircuitPeakmeter
        );

    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    ~CRenderStreamEngine();

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    PrepareHardware();

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    ReleaseHardware();

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    AssignDrmContentId(
        _In_ ULONG          DrmContentId,
        _In_ PACXDRMRIGHTS  DrmRights
        );

    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    SetRenderPacket(
        _In_    ULONG           Packet,
        _In_    ULONG           Flags,
        _In_    ULONG           EosPacketLength
        );

    // The owner remains alive while the capture pass holds the loopback lock.
    ULONGLONG PauseEndPlusOne() { return (ULONGLONG)ReadNoFence64(&m_LbPauseEndPlusOne); }
    ULONGLONG AbsoluteEosEndPlusOne();
    VOID CopyReleasedPackets(ULONGLONG DemandEnd);
    VOID RefreshReissuedPackets();

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    Run();

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    Pause();

protected:
    CSaveData m_SaveData;

    __drv_maxIRQL(DISPATCH_LEVEL)
    VOID BeginRunClock() override;

    // The first Run and a tapped Pause publish from DISPATCH_LEVEL without a passive spin-lock acquisition.
    KDPC                m_TransitionDpc;
    KEVENT              m_TransitionDone;
    BOOLEAN             m_FirstRunPending = FALSE;
    static KDEFERRED_ROUTINE TransitionDpc;

    BOOLEAN m_TapRunning = FALSE; // under the cable's loopback lock
    BOOLEAN m_TapAtEos = FALSE;   // this prepared stream retired its final valid frame
    BOOLEAN m_TapProtected = FALSE;
    ULONGLONG m_TapResumePacket = 0; // previously protected DMA slots must retire before export resumes
    ULONGLONG m_TapFrame = 0; // next frame on this stream (including a partially played packet at Pause)
    ULONG TapFormat();
    VOID TapSetFormat();
    VOID TapRetire(ULONGLONG Packet, ULONG Frames, BOOLEAN AtPause);
    VOID TapIdle();
    VOID TapPauseLocked();
    __declspec(noinline) VOID TapSetProtection(BOOLEAN Protected);

    // noise-filter (TODO 19): the render half of the loopback pair.
    ULONGLONG           m_LbNextPacket;     // the next render packet to copy into the ring (on m_CurrentPacket's count)
    volatile LONG64     m_LbReleased;       // atomic two-slot generation tags and EOS seal (LoopbackReleasePacket)
    // A repeated literal release can replace a DMA payload we already copied ahead. Each slot's notification word holds
    // its exact packet generation and a revision; only the ring lock's holder changes the corresponding publication.
    volatile LONG64     m_LbReissue[MAX_PACKET_COUNT]{};
    LONG64              m_LbPausedReissue[MAX_PACKET_COUNT]{};
    LONG64              m_LbAppliedReissue[MAX_PACKET_COUNT]{};
    ULONGLONG           m_LbPublishedPlusOne[MAX_PACKET_COUNT]{}; // zero for an absent or implicit DMA packet
    ULONGLONG           m_LbRetiredPlusOne{}; // render marks its completion under the ring lock before ACX can reclaim its slot
    volatile LONG64     m_LbPauseEndPlusOne; // absolute demand cutoff, published at Pause entry before waiting on the timer
    ULONGLONG           m_LbPausedPacket;   // current packet and its release snapshot at the cutoff, published by m_LbPauseEndPlusOne
    LONG64              m_LbPausedReleases;
    volatile LONG       m_LbRunBegan;       // true from render Run entry through completion of Pause, including the startup lock wait
    BOOLEAN CopyReleasedPacket();
    PBYTE LoopbackPacketBuffer(ULONG Slot) { return (PBYTE)m_Packets[Slot] + (Slot == 0 ? m_FirstPacketOffset : 0); }

    // noinline: called from PAGE code (Run, Pause, ReleaseHardware, the destructor) and takes the ring's spin lock. Inlined
    // into a PAGE function, its locked region would be pageable code running at DISPATCH_LEVEL (a bugcheck once paged out,
    // and at once under Driver Verifier).
    __declspec(noinline)
    __drv_maxIRQL(DISPATCH_LEVEL)
    VOID
    LoopbackRenderPass(
        _In_    BOOLEAN         AtRun
        );

    // noinline: called from PAGE code (Run, Pause, ReleaseHardware, the destructor) and takes the ring's spin lock. Inlined
    // into a PAGE function, its locked region would be pageable code running at DISPATCH_LEVEL (a bugcheck once paged out,
    // and at once under Driver Verifier).
    __declspec(noinline)
    __drv_maxIRQL(DISPATCH_LEVEL)
    VOID
    LoopbackRenderStop(
        _In_    BOOLEAN         ReleaseOwnership
        );

    virtual
    __drv_maxIRQL(DISPATCH_LEVEL)
    VOID
    ProcessPacket();

};

class CCaptureStreamEngine : public CStreamEngine
{
public:
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    CCaptureStreamEngine(
        _In_    ACXSTREAM       Stream,
        _In_    ACXDATAFORMAT   StreamFormat
        );

    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    ~CCaptureStreamEngine();

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    PrepareHardware();

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    ReleaseHardware();

    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    GetCapturePacket(
        _Out_   ULONG         * LastCapturePacket,
        _Out_   ULONGLONG     * QPCPacketStart,
        _Out_   BOOLEAN       * MoreData
        );

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    Run();

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    Pause();

protected:
    ToneGenerator   m_ToneGenerator;
    CWaveReader     m_WaveReader;
    DWORD           m_EnableWaveCapture;
    UNICODE_STRING  m_HostCaptureFileName;
    UNICODE_STRING  m_LoopbackCaptureFileName;

    // noise-filter (TODO 19): the capture half of the loopback pair.
    ULONG           m_LbLagFrames;      // LOOPBACK_LAG_HNS in frames, rounded up, plus one
    ULONG           m_LbAnchorLead;     // the render lead it reads behind (LOOPBACK_RING.RenderLeadFrames at its latest pass)

    // noise-filter (TODO 19, spike check 4): its cable's app-fed ring (Cable.h, m_Cable->Ring).
    BOOLEAN         m_AppFormatOk;      // 48 kHz float32 stereo, whole frames (snapshotted at Run): the app ring may be copied
    ULONGLONG       m_AppEnd;           // its place on the copy's time line: the end of what it has had (AppRingPlayCopy)
    ULONGLONG       m_AppEndAttach;     // the attachment m_AppEnd is from (NF_VMIC_RING_STATS.Attaches; 0: none yet)
    ULONG           m_AppOtherLead;     // the reader packet its latest pass played the copy behind (AppRingOtherPass: a shorter
                                        // one next is a counted skip, a longer one counted silence)
    BOOLEAN         m_AppOtherValid;    // its latest pass this run played the copy: a handoff to this stream counts what it skips
    ULONGLONG       m_AppLiveAttach; // attachment whose LiveStreams count includes this run, or zero
    BOOLEAN         m_AppNoSlot;        // it gave the reader slot up (AppRingReaderStop) and may take it only after its next Run

    // noise-filter (TODO 19): its open entries in the event logs (Sequence; 0: none), each a run extended while it lasts
    // (nf_vmic.h, "The event logs"). A run ends at a pass without its silence, at Run, and wherever its source stops serving
    // the stream's passes: the app ring's runs at a pass with no ring attached or of another attachment than m_EvAttach (an
    // ATTACH between two passes), the loopback's at a pass the app ring served or the loopback zero-filled for want of a
    // render stream or format. Only this stream's passes (and Run, its timer stopped) touch them, the app ring's under its lock.
    ULONGLONG       m_EvUnderrun;       // its underrun run as the reader (READER_UNDERRUN)
    ULONGLONG       m_EvSilence;        // its run of silence playing the copy (SECONDARY_UNDERRUN)
    ULONGLONG       m_EvLate;           // its reads past the copy's end (LATE_READ), and the time-line frame they reach
    ULONGLONG       m_EvLateEnd;
    ULONGLONG       m_EvAttach;         // the attachment (NF_VMIC_RING_STATS.Attaches) the three above are of
    ULONGLONG       m_EvLbUnderrun;     // its loopback underrun run (LOOPBACK_UNDERRUN)

    // noinline: takes the ring's spin lock; kept out of line as its render counterparts are, so no PAGE caller can inline it.
    __declspec(noinline)
    __drv_maxIRQL(DISPATCH_LEVEL)
    VOID
    LoopbackCapturePass(
        _In_                            ULONGLONG Packet,
        _Out_writes_bytes_(PacketSize)  PBYTE   PacketBuffer,
        _In_                            ULONG   PacketSize
        );

    // noinline: takes the app ring's spin lock; out of line as LoopbackCapturePass is. TRUE: an app ring was attached and this
    // pass was served from it (audio or silence); FALSE: none attached, so the loopback serves the pass.
    __declspec(noinline)
    __drv_maxIRQL(DISPATCH_LEVEL)
    BOOLEAN
    AppRingCapturePass(
        _In_                            ULONGLONG Packet,
        _Out_writes_bytes_(PacketSize)  PBYTE   PacketBuffer,
        _In_                            ULONG   PacketSize
        );

    // The pass of a stream that isn't the reader: the reader's copy, the reader's packet and a lag behind, moving on at once
    // (a counted skip) when that packet shrinks. App ring lock held (AppRingCapturePass).
    __drv_requiresIRQL(DISPATCH_LEVEL)
    VOID
    AppRingOtherPass(
        _In_                            ULONGLONG Packet,
        _Out_writes_bytes_(PacketSize)  PBYTE   PacketBuffer,
        _In_                            ULONG   PacketSize
        );

    // Frames frames (8 bytes each) of the reader's copy for this stream, never one it has had (m_AppEnd). App ring lock held,
    // ring published.
    __drv_requiresIRQL(DISPATCH_LEVEL)
    VOID
    AppRingPlayCopy(
        _In_                                ULONGLONG   From,
        _In_                                ULONG       Frames,
        _Out_writes_bytes_(Frames * 8)      PBYTE       Dest
        );

    // This stream's place moves to End, if that is later (or End starts it, in a new attachment). App ring lock held.
    __drv_requiresIRQL(DISPATCH_LEVEL)
    VOID
    AppRingPlaceReached(
        _In_                                ULONGLONG   End
        );

    // An app ring event of this stream's (nf_vmic.h, "The event logs"): Kind, Frames, the span [SpanFrom, SpanTo) on the
    // time line, and its stream, packet, attachment and READER and PAUSING flags. App ring lock held.
    __drv_requiresIRQL(DISPATCH_LEVEL)
    VOID
    AppRingEventInit(
        _Out_                               PNF_VMIC_EVENT  Event,
        _In_                                USHORT          Kind,
        _In_                                ULONGLONG       Frames,
        _In_                                ULONGLONG       SpanFrom,
        _In_                                ULONGLONG       SpanTo
        );

    // Logs a skip of this stream's of [Lo, Hi) on the copy's time line (Frames: its count) in the skip log, with the ring's
    // frames the copy holds as audio there; with Claim, what the copy doesn't hold yet is claimed for the reader's writes to
    // fill in. Returns the entry's Sequence. App ring lock held.
    __drv_requiresIRQL(DISPATCH_LEVEL)
    ULONGLONG
    AppRingLogSkip(
        _In_                                USHORT          Kind,
        _In_                                ULONGLONG       Frames,
        _In_                                ULONGLONG       Lo,
        _In_                                ULONGLONG       Hi,
        _In_                                BOOLEAN         Claim
        );

    // Gives the reader slot up, if this stream holds it, and bars it from the slot until its next Run (m_AppNoSlot). noinline:
    // called from PAGE code (Pause, ReleaseHardware, the destructor) and takes the app ring's spin lock. Inlined into a PAGE
    // function, its locked region would be pageable code at DISPATCH_LEVEL.
    __declspec(noinline)
    __drv_maxIRQL(DISPATCH_LEVEL)
    VOID
    AppRingReaderStop();

    virtual
    __drv_maxIRQL(DISPATCH_LEVEL)
    VOID
    ProcessPacket();

    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    ReadRegistrySettings();
};

class CBufferedCaptureStreamEngine : public CCaptureStreamEngine
{
public:
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    CBufferedCaptureStreamEngine(
        _In_ ACXSTREAM          Stream,
        _In_ ACXDATAFORMAT      StreamFormat,
        _In_ CKeywordDetector * KeywordDetector
        );

    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    ~CBufferedCaptureStreamEngine();

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    Run();

    virtual
    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    Pause();

    __drv_maxIRQL(PASSIVE_LEVEL)
    PAGED_CODE_SEG
    NTSTATUS
    GetCapturePacket(
        _Out_   ULONG         * LastCapturePacket,
        _Out_   ULONGLONG     * QPCPacketStart,
        _Out_   BOOLEAN       * MoreData
        );

protected:
    virtual
    __drv_maxIRQL(DISPATCH_LEVEL)
    VOID
    ProcessPacket();

    CKeywordDetector * m_KeywordDetector;
};

// Define circuit/stream pin context.
//
typedef struct _STREAM_TIMER_CONTEXT {
    CStreamEngine * StreamEngine;
} STREAM_TIMER_CONTEXT, *PSTREAM_TIMER_CONTEXT;

WDF_DECLARE_CONTEXT_TYPE_WITH_NAME(STREAM_TIMER_CONTEXT, GetStreamTimerContext)
